//! Catalog and downloader tests against a loopback HTTP server: no network.
use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

#[derive(Clone, Default)]
struct Behavior {
    /// Ignore Range and always send the whole file.
    no_range: bool,
    /// Close the connection after this many body bytes on these requests.
    cut_after: Option<(usize, Vec<usize>)>,
    /// Throttle each chunk, so tests can pause mid-stream.
    slow: bool,
    /// Every response is this status, with no body.
    status: Option<u16>,
}
struct Server {
    base: String,
    requests: Arc<AtomicUsize>,
    ranges: Arc<Mutex<Vec<Option<u64>>>>,
}
/// Serves `files` (path → bytes) over HTTP/1.1 with Range support.
async fn serve(files: Vec<(&'static str, Vec<u8>)>, behavior: Behavior) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let files: Arc<HashMap<String, Vec<u8>>> = Arc::new(
        files
            .into_iter()
            .map(|(p, b)| (format!("/{p}"), b))
            .collect(),
    );
    let (count, seen) = (requests.clone(), ranges.clone());
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (files, behavior, count, seen) =
                (files.clone(), behavior.clone(), count.clone(), seen.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let n = count.fetch_add(1, Ordering::SeqCst);
                let head = String::from_utf8_lossy(&head).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let range = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_string)
                    })
                    .and_then(|r| r.trim_end_matches('-').parse::<u64>().ok());
                seen.lock().unwrap().push(range);
                if let Some(status) = behavior.status {
                    let _ = socket
                        .write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes())
                        .await;
                    return;
                }
                let Some(data) = files.get(&path) else {
                    let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                    return;
                };
                let total = data.len() as u64;
                let (status, start) = match range {
                    Some(start) if !behavior.no_range && start < total => {
                        ("206 Partial Content", start)
                    }
                    Some(start) if !behavior.no_range && start >= total => {
                        let _ = socket
                            .write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\ncontent-range: bytes */{total}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes())
                            .await;
                        return;
                    }
                    _ => ("200 OK", 0),
                };
                let slice = &data[start as usize..];
                let mut header = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n",
                    slice.len()
                );
                if status.starts_with("206") {
                    header += &format!("content-range: bytes {start}-{}/{total}\r\n", total - 1);
                }
                header += "\r\n";
                if socket.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                let cut = behavior
                    .cut_after
                    .as_ref()
                    .filter(|(_, which)| which.contains(&n))
                    .map(|(at, _)| *at);
                let send = cut.map_or(slice.len(), |c| c.min(slice.len()));
                for chunk in slice[..send].chunks(1024) {
                    if socket.write_all(chunk).await.is_err() {
                        return;
                    }
                    if behavior.slow {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }
                let _ = socket.flush().await;
                // Dropping the socket after a cut leaves the body short.
            });
        }
    });
    Server {
        base,
        requests,
        ranges,
    }
}

fn entry(server: &str, model: &[u8], tokenizer: &[u8]) -> CatalogModel {
    CatalogModel {
        id: "tiny".into(),
        name: "Tiny".into(),
        label: None,
        summary: "Test model".into(),
        tradeoff: None,
        good_for: vec!["Tests".into()],
        recommended: true,
        engine: EngineRequirements {
            architecture: "qwen3".into(),
            parameters: 1,
            quantization: "Q8_0".into(),
        },
        model: CatalogFile {
            file: "tiny.gguf".into(),
            url: format!("{server}/model.gguf"),
            bytes: model.len() as u64,
            sha256: sha(model),
        },
        tokenizer: CatalogFile {
            file: "tokenizer.json".into(),
            url: format!("{server}/tokenizer.json"),
            bytes: tokenizer.len() as u64,
            sha256: sha(tokenizer),
        },
    }
}
struct Fixture {
    _dir: TempDir,
    downloads: Arc<Downloads>,
    events: Arc<Mutex<Vec<Progress>>>,
    model: CatalogModel,
}
fn fixture(model: CatalogModel) -> Fixture {
    let dir = TempDir::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let downloads = Downloads::new(
        dir.0.join("models"),
        vec![model.clone()],
        reqwest::Client::new(),
        Arc::new(move |p: &Progress| sink.lock().unwrap().push(p.clone())),
    )
    .with_retry(RetryPolicy {
        attempts: 3,
        base: Duration::from_millis(5),
    })
    .with_free_space(|_| Ok(u64::MAX));
    Fixture {
        _dir: dir,
        downloads: Arc::new(downloads),
        events,
        model,
    }
}
/// A unique folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("flare-models-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn partials(f: &Fixture) -> Vec<String> {
    std::fs::read_dir(f.downloads.root.join(PARTIAL_DIR))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}
async fn run(f: &Fixture) -> DownloadState {
    let control = f.downloads.register(&f.model.id);
    f.downloads.run(f.model.clone(), control).await
}

#[test]
fn shipped_catalog_is_valid_and_runnable_by_the_engine() {
    let models = catalog();
    assert!(models.iter().any(|m| m.recommended));
    let qwen = models.iter().find(|m| m.id == "qwen3-0.6b-q8_0").unwrap();
    assert_eq!(qwen.engine.quantization, "Q8_0");
    assert!(qwen
        .model
        .url
        .contains("/resolve/23749fefcc72300e3a2ad315e1317431b06b590a/"));
    assert_eq!(qwen.model.bytes, 639_446_688);
    assert_eq!(qwen.label.as_deref(), Some("Fast"));
    // Exactly one default, and every entry explains how it differs.
    assert_eq!(models.iter().filter(|m| m.recommended).count(), 1);
    assert!(models
        .iter()
        .all(|m| m.label.is_some() && m.tradeoff.is_some()));
    let better = models.iter().find(|m| m.id == "qwen3-1.7b-q4_k_m").unwrap();
    assert_eq!(
        (better.label.as_deref(), better.engine.quantization.as_str()),
        (Some("Better"), "Q4_K_M")
    );
    assert_eq!(better.model.bytes, 1_107_409_472);
    // All Qwen3 sizes share one tokenizer.
    assert!(models
        .iter()
        .all(|m| m.tokenizer.sha256 == qwen.tokenizer.sha256));
}

#[test]
fn catalog_validation_rejects_unsafe_or_unrunnable_entries() {
    let good = entry(
        "https://huggingface.co/o/r/resolve/0123456789abcdef0123456789abcdef01234567",
        b"m",
        b"t",
    );
    assert_eq!(validate(&[good.clone()]), Ok(()));
    let broken: Vec<(&str, Box<dyn Fn(&mut CatalogModel)>)> = vec![
        (
            "plain http",
            Box::new(|m| m.model.url = m.model.url.replace("https:", "http:")),
        ),
        (
            "other host",
            Box::new(|m| m.model.url = m.model.url.replace("huggingface.co", "example.com")),
        ),
        (
            "lookalike host",
            Box::new(|m| {
                m.model.url = m
                    .model
                    .url
                    .replace("huggingface.co", "huggingface.co.evil.io")
            }),
        ),
        (
            "branch, not commit",
            Box::new(|m| m.model.url = "https://huggingface.co/o/r/resolve/main/model.gguf".into()),
        ),
        ("query string", Box::new(|m| m.model.url += "?download=1")),
        ("short hash", Box::new(|m| m.model.sha256.truncate(10))),
        (
            "uppercase hash",
            Box::new(|m| m.model.sha256 = m.model.sha256.to_uppercase()),
        ),
        ("empty size", Box::new(|m| m.tokenizer.bytes = 0)),
        (
            "path traversal",
            Box::new(|m| m.model.file = "../evil.gguf".into()),
        ),
        ("hidden file", Box::new(|m| m.model.file = ".x.gguf".into())),
        ("not gguf", Box::new(|m| m.model.file = "model.bin".into())),
        (
            "too large for the engine",
            Box::new(|m| m.engine.parameters = 4_000_000_000),
        ),
        (
            "quantization without a kernel",
            Box::new(|m| m.engine.quantization = "IQ2_XS".into()),
        ),
        ("empty label", Box::new(|m| m.label = Some(" ".into()))),
        (
            "label that is a sentence",
            Box::new(|m| m.label = Some("The best one for most people".into())),
        ),
        (
            "empty tradeoff",
            Box::new(|m| m.tradeoff = Some(String::new())),
        ),
        (
            "other architecture",
            Box::new(|m| m.engine.architecture = "llama".into()),
        ),
        ("bad id", Box::new(|m| m.id = "../x".into())),
    ];
    for (why, edit) in broken {
        let mut m = good.clone();
        edit(&mut m);
        assert!(validate(&[m]).is_err(), "{why} should be rejected");
    }
    assert!(validate(&[good.clone(), good]).is_err(), "duplicate ids");
    assert!(validate(&[]).is_err());
}

#[test]
fn redirects_stay_on_allowed_hosts() {
    let ok = |u: &str| allowed_url(&reqwest::Url::parse(u).unwrap());
    assert!(ok("https://huggingface.co/x"));
    assert!(ok("https://us.aws.cdn.hf.co/xet-bridge-us/abc"));
    assert!(ok("https://cdn-lfs.huggingface.co/x"));
    assert!(!ok("http://huggingface.co/x"));
    assert!(!ok("https://hf.co.evil.io/x"));
    assert!(!ok("https://evilhf.co/x"));
    assert!(!ok("https://user:pw@huggingface.co/x"));
    assert!(!ok("https://huggingface.co:8443/x"));
}

#[test]
fn content_range_must_run_to_the_end() {
    assert_eq!(parse_content_range("bytes 100-999/1000"), Some((100, 1000)));
    assert_eq!(parse_content_range("bytes 100-500/1000"), None);
    assert_eq!(parse_content_range("bytes */1000"), None);
    assert_eq!(parse_content_range("items 0-1/2"), None);
}

#[tokio::test]
async fn downloads_verifies_and_installs_both_files() {
    let (model, tokenizer) = (body(300_000, 1), body(5_000, 2));
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        Behavior::default(),
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    let paths = f.downloads.installed("tiny").expect("installed");
    assert_eq!(std::fs::read(&paths.model).unwrap(), model);
    assert_eq!(std::fs::read(&paths.tokenizer).unwrap(), tokenizer);
    assert!(partials(&f).is_empty(), "no partial files are left behind");
    let last = f.events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (last.state, last.received, last.total),
        (DownloadState::Installed, 305_000, 305_000)
    );
    let view = f.downloads.list();
    assert!(view.models[0].installed.is_some() && view.models[0].download.is_none());
}

#[tokio::test]
async fn checksum_mismatch_deletes_the_file_and_installs_nothing() {
    let (model, tokenizer) = (body(50_000, 1), body(5_000, 2));
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        Behavior::default(),
    )
    .await;
    let mut entry = entry(&server.base, &model, &tokenizer);
    entry.model.sha256 = sha(b"something else");
    let f = fixture(entry);
    assert_eq!(run(&f).await, DownloadState::Failed);
    let last = f.events.lock().unwrap().last().cloned().unwrap();
    assert!(last.message.unwrap().contains("didn't match its checksum"));
    assert!(f.downloads.installed("tiny").is_none());
    assert!(
        !f.downloads.model_dir("tiny").join("tiny.gguf").exists(),
        "never under its real name"
    );
    assert!(
        !f.downloads.partial(&f.model, &f.model.model).exists(),
        "the bad file is deleted"
    );
}

#[tokio::test]
async fn dropped_connection_resumes_with_a_range_request() {
    let (model, tokenizer) = (body(200_000, 3), body(4_000, 4));
    // The first tokenizer and model requests are cut short.
    let behavior = Behavior {
        cut_after: Some((3_000, vec![0, 2])),
        ..Default::default()
    };
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        behavior,
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    assert_eq!(
        std::fs::read(f.downloads.installed("tiny").unwrap().model).unwrap(),
        model
    );
    let ranges = server.ranges.lock().unwrap().clone();
    assert_eq!(ranges, vec![None, Some(3_000), None, Some(3_000)]);
}

#[tokio::test]
async fn resume_after_pause_continues_from_the_partial_file() {
    let (model, tokenizer) = (body(400_000, 5), body(2_000, 6));
    let behavior = Behavior {
        slow: true,
        ..Default::default()
    };
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        behavior,
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    let control = f.downloads.register("tiny");
    let job = {
        let (downloads, model) = (f.downloads.clone(), f.model.clone());
        tokio::spawn(async move { downloads.run(model, control).await })
    };
    // Pause once some of the model has arrived.
    let part = f.downloads.partial(&f.model, &f.model.model);
    while Downloads::file_len(&part) < 20_000 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f.downloads.pause("tiny");
    assert_eq!(job.await.unwrap(), DownloadState::Paused);
    let kept = Downloads::file_len(&part);
    assert!(kept >= 20_000 && kept < 400_000);
    // A fresh run (as after relaunch) lists it as resumable, then resumes.
    let listed = f.downloads.list().models[0].download.clone().unwrap();
    assert_eq!(listed.state, DownloadState::Paused);
    assert_eq!(run(&f).await, DownloadState::Installed);
    assert_eq!(
        server.ranges.lock().unwrap().last().cloned().flatten(),
        Some(kept)
    );
    assert_eq!(
        std::fs::read(f.downloads.installed("tiny").unwrap().model).unwrap(),
        model
    );
}

#[tokio::test]
async fn server_without_range_support_restarts_the_file_cleanly() {
    let (model, tokenizer) = (body(80_000, 7), body(1_000, 8));
    let behavior = Behavior {
        no_range: true,
        cut_after: Some((10_000, vec![1])),
        ..Default::default()
    };
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        behavior,
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    assert_eq!(
        std::fs::read(f.downloads.installed("tiny").unwrap().model).unwrap(),
        model
    );
}

#[tokio::test]
async fn cancel_stops_the_download_and_removes_partial_files() {
    let (model, tokenizer) = (body(400_000, 9), body(2_000, 10));
    let behavior = Behavior {
        slow: true,
        ..Default::default()
    };
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        behavior,
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    f.downloads.start("tiny").unwrap();
    let part = f.downloads.partial(&f.model, &f.model.model);
    while Downloads::file_len(&part) < 10_000 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f.downloads.cancel("tiny").unwrap();
    while f.downloads.control("tiny").is_some() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        partials(&f).is_empty(),
        "partials removed: {:?}",
        partials(&f)
    );
    assert!(f.downloads.installed("tiny").is_none());
    let view = f.downloads.list();
    assert_eq!(
        view.models[0].download.as_ref().unwrap().state,
        DownloadState::Cancelled
    );
    // Leftovers from an earlier run are removed too.
    std::fs::write(&part, b"stale").unwrap();
    f.downloads.cancel("tiny").unwrap();
    assert!(!part.exists());
}

fn both(model: &[u8], tokenizer: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("model.gguf", model.to_vec()),
        ("tokenizer.json", tokenizer.to_vec()),
    ]
}

/// Whenever partial files are about to be deleted, gives another thread 200 ms
/// to look, as the UI could. Collects what it saw left behind with no job.
fn watch_cleanup(f: &Fixture) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (downloads, found) = (Arc::downgrade(&f.downloads), seen.clone());
    let part = f.downloads.partial(&f.model, &f.model.tokenizer);
    *f.downloads.before_discard.lock().unwrap() = Some(Box::new(move || {
        let (downloads, found, part) = (downloads.clone(), found.clone(), part.clone());
        let (done, looked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Some(downloads) = downloads.upgrade() else {
                return;
            };
            let jobs = downloads.jobs.lock().unwrap();
            if jobs.is_empty() && part.exists() {
                found.lock().unwrap().push(part.display().to_string());
            }
            let _ = done.send(());
        });
        let _ = looked.recv_timeout(Duration::from_millis(200));
    }));
    seen
}

#[tokio::test]
async fn a_cancelled_job_is_not_gone_until_its_files_are() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    let left = watch_cleanup(&f);
    let part = f.downloads.partial(&f.model, &f.model.tokenizer);
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, &tokenizer[..100]).unwrap();
    let control = f.downloads.register("tiny");
    f.downloads.cancel("tiny").unwrap();
    let state = f.downloads.run(f.model.clone(), control).await;
    assert_eq!(state, DownloadState::Cancelled);
    assert!(!part.exists());
    assert!(left.lock().unwrap().is_empty(), "{left:?}");
}

#[tokio::test]
async fn cancelling_a_paused_download_keeps_new_ones_out_until_it_is_clean() {
    let f = fixture(entry("http://127.0.0.1:9", b"model", b"tokenizer"));
    let left = watch_cleanup(&f);
    let part = f.downloads.partial(&f.model, &f.model.tokenizer);
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, b"paused").unwrap();
    f.downloads.cancel("tiny").unwrap();
    assert!(!part.exists());
    assert!(left.lock().unwrap().is_empty(), "{left:?}");
}

#[tokio::test]
async fn a_cancel_outlasts_a_pause_and_a_failure() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(
        both(&model, &tokenizer),
        Behavior {
            slow: true,
            ..Default::default()
        },
    )
    .await;
    let missing = serve(vec![], Behavior::default()).await;
    for (base, pause) in [(&server.base, true), (&missing.base, false)] {
        let f = fixture(entry(base, &model, &tokenizer));
        let part = f.downloads.partial(&f.model, &f.model.tokenizer);
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, &tokenizer[..100]).unwrap();
        let control = f.downloads.register("tiny");
        f.downloads.cancel("tiny").unwrap();
        if pause {
            f.downloads.pause("tiny");
        }
        let state = f.downloads.run(f.model.clone(), control).await;
        assert_eq!(state, DownloadState::Cancelled, "pause: {pause}");
        assert!(!part.exists());
    }
}

#[tokio::test]
async fn resuming_at_once_is_not_reported_as_still_paused() {
    let (model, tokenizer) = (body(4_000_000, 9), body(2_000, 10));
    let server = serve(
        both(&model, &tokenizer),
        Behavior {
            slow: true,
            ..Default::default()
        },
    )
    .await;
    let mut f = fixture(entry(&server.base, &model, &tokenizer));
    // Resume from another thread the moment the pause is announced.
    let target = Arc::new(Mutex::new(std::sync::Weak::<Downloads>::new()));
    let resume = target.clone();
    let (resumed, wait) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Handle::current();
    let downloads = Arc::new(
        Downloads::new(
            f.downloads.root.clone(),
            vec![f.model.clone()],
            reqwest::Client::new(),
            Arc::new(move |p: &Progress| {
                if p.state != DownloadState::Paused {
                    return;
                }
                let downloads = resume.lock().unwrap().upgrade().unwrap();
                let (resumed, runtime) = (resumed.clone(), runtime.clone());
                let (done, started) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _runtime = runtime.enter();
                    downloads.start("tiny").unwrap();
                    let _ = done.send(());
                    let _ = resumed.send(());
                });
                let _ = started.recv_timeout(Duration::from_millis(200));
            }),
        )
        .with_free_space(|_| Ok(u64::MAX)),
    );
    *target.lock().unwrap() = Arc::downgrade(&downloads);
    f.downloads = downloads.clone();
    let control = downloads.register("tiny");
    downloads.pause("tiny");
    let state = downloads.run(f.model.clone(), control).await;
    assert_eq!(
        state,
        DownloadState::Paused,
        "{:?}",
        downloads.list().models[0].download
    );
    tokio::task::spawn_blocking(move || wait.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    assert!(downloads.control("tiny").is_some());
    let shown = downloads.list().models[0].download.clone().unwrap();
    assert_eq!(shown.state, DownloadState::Downloading);
    downloads.cancel("tiny").unwrap();
}

/// Cancels from the event that announces verification, so the cancel always
/// lands after every byte arrived: during the first file's check, then the last.
#[tokio::test]
async fn a_cancel_during_verification_never_installs() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    for checks in [1, 2] {
        let dir = TempDir::new();
        let model = entry(&server.base, &model, &tokenizer);
        let control = Arc::new(AtomicU8::new(RUN));
        let (signal, seen) = (control.clone(), AtomicUsize::new(0));
        let downloads = Downloads::new(
            dir.0.join("models"),
            vec![model.clone()],
            reqwest::Client::new(),
            Arc::new(move |p: &Progress| {
                if p.state == DownloadState::Verifying
                    && seen.fetch_add(1, Ordering::SeqCst) + 1 == checks
                {
                    signal.store(CANCEL, Ordering::SeqCst);
                }
            }),
        );
        let state = downloads.run(model.clone(), control).await;
        assert_eq!(state, DownloadState::Cancelled, "check {checks}");
        let shown = downloads.list().models[0].download.clone().unwrap();
        assert_eq!((shown.state, shown.received), (state, 0), "check {checks}");
        assert!(downloads.installed("tiny").is_none());
        for file in model.files() {
            assert!(!downloads.partial(&model, file).exists());
            assert!(!downloads.final_path(&model, file).exists());
        }
    }
}

/// The last moment a cancel can arrive: every file verified, none in place.
#[tokio::test]
async fn a_cancel_after_verification_still_installs_nothing() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    let control = f.downloads.register("tiny");
    let result = f.downloads.download(&f.model, &control).await;
    assert!(result.is_ok());
    assert_eq!(partials(&f).len(), 2);
    f.downloads.cancel("tiny").unwrap();
    let state = f.downloads.finish(&f.model, &control, result);
    assert_eq!(state, DownloadState::Cancelled);
    assert!(partials(&f).is_empty());
    assert!(!f.downloads.model_dir("tiny").exists());
}

#[tokio::test]
async fn models_sharing_a_tokenizer_finish_on_their_own() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    let first = entry(&server.base, &model, &tokenizer);
    let mut second = first.clone();
    second.id = "other".into();
    let f = fixture(first.clone());
    let downloads = Downloads::new(
        f.downloads.root.clone(),
        vec![first.clone(), second.clone()],
        reqwest::Client::new(),
        Arc::new(|_: &Progress| {}),
    );
    let (one, two) = (downloads.register("tiny"), downloads.register("other"));
    let tokenizers = [&first, &second].map(|m| downloads.partial(m, &m.tokenizer));
    let results = (
        downloads.download(&first, &one).await,
        downloads.download(&second, &two).await,
    );
    assert!(tokenizers.iter().all(|part| part.exists()));
    downloads.cancel("tiny").unwrap();
    assert_eq!(
        downloads.finish(&first, &one, results.0),
        DownloadState::Cancelled
    );
    assert!(!tokenizers[0].exists() && tokenizers[1].exists());
    // These two also share the model file, which real entries never do.
    std::fs::write(downloads.partial(&second, &second.model), &model).unwrap();
    assert_eq!(
        downloads.finish(&second, &two, results.1),
        DownloadState::Installed
    );
}

#[tokio::test]
async fn a_cancel_after_the_install_reports_it_installed() {
    let (model, tokenizer) = (body(10_000, 9), body(2_000, 10));
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    f.downloads.cancel("tiny").unwrap();
    assert!(f.downloads.installed("tiny").is_some());
    let last = f.events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.state, DownloadState::Installed);
}

#[tokio::test]
async fn suspend_pauses_and_returning_resumes() {
    let (model, tokenizer) = (body(300_000, 11), body(2_000, 12));
    let behavior = Behavior {
        slow: true,
        ..Default::default()
    };
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        behavior,
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    f.downloads.start("tiny").unwrap();
    let part = f.downloads.partial(&f.model, &f.model.model);
    while Downloads::file_len(&part) < 10_000 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f.downloads.suspend();
    while f.downloads.control("tiny").is_some() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let paused = f.downloads.list().models[0].download.clone().unwrap();
    assert_eq!(paused.state, DownloadState::Paused);
    assert!(paused.message.unwrap().contains("background"));
    f.downloads.resume_suspended();
    for _ in 0..2_000 {
        if f.downloads.installed("tiny").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        std::fs::read(f.downloads.installed("tiny").unwrap().model).unwrap(),
        model
    );
}

#[tokio::test]
async fn persistent_failures_give_up_with_a_clear_message_and_keep_progress() {
    let (model, tokenizer) = (body(10_000, 13), body(1_000, 14));
    let server = serve(
        vec![],
        Behavior {
            status: Some(503),
            ..Default::default()
        },
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Failed);
    // One try plus three retries.
    assert_eq!(server.requests.load(Ordering::SeqCst), 4);
    let last = f.events.lock().unwrap().last().cloned().unwrap();
    assert!(last.message.unwrap().contains("HTTP 503"));
}

#[tokio::test]
async fn not_found_fails_without_retrying() {
    let (model, tokenizer) = (body(10_000, 15), body(1_000, 16));
    let server = serve(vec![], Behavior::default()).await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Failed);
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
}

#[test]
fn storage_check_refuses_when_space_is_short() {
    let (model, tokenizer) = (body(1_000, 1), body(1_000, 2));
    let mut f = fixture(entry("http://127.0.0.1:9", &model, &tokenizer));
    let downloads = Downloads::new(
        f.downloads.root.clone(),
        vec![f.model.clone()],
        reqwest::Client::new(),
        Arc::new(|_: &Progress| {}),
    )
    .with_free_space(|_| Ok(STORAGE_HEADROOM + 500));
    let error = downloads.check_space(&f.model).unwrap_err();
    assert!(
        error.contains("needs") && error.contains("free storage"),
        "{error}"
    );
    let roomy = Downloads::new(
        f.downloads.root.clone(),
        vec![f.model.clone()],
        reqwest::Client::new(),
        Arc::new(|_: &Progress| {}),
    )
    .with_free_space(|_| Ok(STORAGE_HEADROOM + 2_000));
    assert_eq!(roomy.check_space(&f.model), Ok(()));
    // `start` refuses before creating any job or file.
    f.downloads = Arc::new(downloads);
    assert!(f.downloads.start("tiny").is_err());
    assert!(f.downloads.control("tiny").is_none());
    assert!(partials(&f).is_empty());
}

#[tokio::test]
async fn delete_removes_an_installed_model() {
    let (model, tokenizer) = (body(20_000, 17), body(1_000, 18));
    let server = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        Behavior::default(),
    )
    .await;
    let f = fixture(entry(&server.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    f.downloads.delete("tiny").unwrap();
    assert!(f.downloads.installed("tiny").is_none());
    assert!(!f.downloads.model_dir("tiny").exists());
    assert!(f.downloads.list().models[0].download.is_none());
    assert!(f.downloads.delete("missing").is_err());
}

/// Deleting `tiny` succeeds, removes its own files and keeps `own` as it was.
fn delete_keeps(f: &Fixture, own: &Path, content: &[u8]) {
    f.downloads.delete("tiny").unwrap();
    assert_eq!(std::fs::read(own).unwrap(), content, "{own:?}");
    let left = listed(f);
    assert!(left.installed.is_none() && left.damaged.is_none() && left.download.is_none());
    assert!(partials(f).is_empty());
}

#[tokio::test]
async fn delete_keeps_a_model_the_user_chose_elsewhere() {
    let (f, _server, model) = installed(Behavior::default()).await;
    // The very same model, under the same name, outside the models folder.
    let elsewhere = TempDir::new();
    let own = elsewhere.0.join(&f.model.model.file);
    std::fs::write(&own, &model).unwrap();
    delete_keeps(&f, &own, &model);
    assert!(!f.downloads.model_dir("tiny").exists());
}

#[tokio::test]
async fn delete_keeps_what_the_user_put_in_the_models_folder() {
    let (f, _server, _) = installed(Behavior::default()).await;
    let dir = f.downloads.model_dir("tiny");
    let own = dir.join("my-model.gguf");
    std::fs::write(&own, b"mine").unwrap();
    std::fs::create_dir(dir.join("more")).unwrap();
    std::fs::write(dir.join("more/notes.txt"), b"notes").unwrap();
    // A damage marker is Desk's own, so it goes too.
    f.downloads
        .record_damage(&f.model, vec![f.model.model.file.clone()]);
    assert!(dir.join(DAMAGED_FILE).exists());
    delete_keeps(&f, &own, b"mine");
    assert_eq!(std::fs::read(dir.join("more/notes.txt")).unwrap(), b"notes");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    // The model can be downloaded and deleted again around them.
    assert_eq!(run(&f).await, DownloadState::Installed);
    delete_keeps(&f, &own, b"mine");
}

#[tokio::test]
async fn delete_keeps_the_model_selected_in_settings() {
    let (f, _server, _) = installed(Behavior::default()).await;
    // Phones copy a chosen file beside the catalog models' folders, and
    // Settings then points at the copy.
    let selected = ModelFiles {
        model: f.downloads.root.join("own.gguf"),
        tokenizer: f.downloads.root.join("tokenizer.json"),
    };
    std::fs::write(&selected.model, b"selected").unwrap();
    std::fs::write(&selected.tokenizer, b"{}").unwrap();
    delete_keeps(&f, &selected.model, b"selected");
    assert_eq!(std::fs::read(&selected.tokenizer).unwrap(), b"{}");
    // It can still be loaded: nothing marks it missing or damaged.
    use crate::runtime::LoadGuard;
    assert_eq!(CatalogGuard(f.downloads.clone()).refuse(&selected), None);
}

#[cfg(unix)]
#[tokio::test]
async fn delete_and_repair_never_follow_a_link_out_of_the_models_folder() {
    use std::os::unix::fs::symlink;
    let outside = TempDir::new();
    // One file is a link.
    let (f, _server, model) = installed(Behavior::default()).await;
    let own = outside.0.join("tiny.gguf");
    std::fs::write(&own, &model).unwrap();
    let path = f.downloads.final_path(&f.model, &f.model.model);
    std::fs::remove_file(&path).unwrap();
    symlink(&own, &path).unwrap();
    delete_keeps(&f, &own, &model);
    assert!(!f.downloads.model_dir("tiny").exists());

    // The model's whole folder is a link, holding files with the same names.
    let dir = f.downloads.model_dir("tiny");
    let kept = outside.0.join("tokenizer.json");
    std::fs::write(&kept, b"mine").unwrap();
    symlink(&outside.0, &dir).unwrap();
    delete_keeps(&f, &own, &model);
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    assert!(std::fs::symlink_metadata(&dir).is_err(), "the link is gone");

    // A repair deletes files as well; the wrong-size tokenizer makes one due.
    symlink(&outside.0, &dir).unwrap();
    f.downloads.repair("tiny").unwrap();
    while f.downloads.control("tiny").is_some() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    assert_eq!(std::fs::read(&own).unwrap(), model);
    assert!(f.downloads.installed("tiny").is_some());
    assert!(!std::fs::symlink_metadata(&dir).unwrap().is_symlink());
}

// Verification and repair of installed models.

/// An installed model, the server it came from, and its two files' contents.
async fn installed(behavior: Behavior) -> (Fixture, Server, Vec<u8>) {
    let (model, tokenizer) = (body(20_000, 21), body(1_000, 22));
    let good = serve(
        vec![
            ("model.gguf", model.clone()),
            ("tokenizer.json", tokenizer.clone()),
        ],
        Behavior::default(),
    )
    .await;
    let mut f = fixture(entry(&good.base, &model, &tokenizer));
    assert_eq!(run(&f).await, DownloadState::Installed);
    if behavior.status.is_none() {
        return (f, good, model);
    }
    // Same files on disk, but the server now misbehaves.
    let bad = serve(vec![], behavior).await;
    f.model = entry(&bad.base, &model, &tokenizer);
    f.downloads = Arc::new(reopen(&f));
    (f, bad, model)
}
/// The store as a restarted app would see it.
fn reopen(f: &Fixture) -> Downloads {
    let sink = f.events.clone();
    Downloads::new(
        f.downloads.root.clone(),
        vec![f.model.clone()],
        reqwest::Client::new(),
        Arc::new(move |p: &Progress| sink.lock().unwrap().push(p.clone())),
    )
    .with_retry(RetryPolicy {
        attempts: 1,
        base: Duration::from_millis(5),
    })
    .with_free_space(|_| Ok(u64::MAX))
}
fn model_path(f: &Fixture) -> PathBuf {
    f.downloads.final_path(&f.model, &f.model.model)
}
fn files(f: &Fixture) -> ModelFiles {
    ModelFiles {
        model: model_path(f),
        tokenizer: f.downloads.final_path(&f.model, &f.model.tokenizer),
    }
}
/// Flips one byte in the middle, keeping the size.
fn corrupt(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    std::fs::write(path, bytes).unwrap();
}
fn check_now(f: &Fixture) -> DownloadState {
    let stop = f.downloads.begin_check(&f.model).unwrap();
    f.downloads.run_check(&f.model, &stop)
}
fn listed(f: &Fixture) -> ModelEntry {
    f.downloads.list().models.remove(0)
}
fn refusal(f: &Fixture) -> Option<String> {
    use crate::runtime::LoadGuard;
    CatalogGuard(f.downloads.clone()).refuse(&files(f))
}
/// Waits for background work on the model to end.
async fn idle(f: &Fixture) {
    for _ in 0..6000 {
        if f.downloads.jobs.lock().unwrap().is_empty()
            && f.downloads.checks.lock().unwrap().is_empty()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the model stayed busy");
}

#[tokio::test]
async fn a_truncated_file_is_damaged_at_once_and_repaired_only_on_request() {
    let (f, server, model) = installed(Behavior::default()).await;
    assert!(refusal(&f).is_none());
    std::fs::write(model_path(&f), &model[..5_000]).unwrap();

    let entry = listed(&f);
    assert!(entry.installed.is_none());
    let damage = entry.damaged.unwrap();
    assert!(damage.message.contains("tiny.gguf"), "{}", damage.message);
    assert!(!damage.message.contains("tokenizer.json"));
    assert_eq!(Path::new(&damage.paths.model), model_path(&f));
    assert!(refusal(&f).unwrap().contains("Download again"));

    // Neither a plain download nor time replaces the file.
    let before = server.requests.load(Ordering::SeqCst);
    assert!(f.downloads.start("tiny").is_err());
    assert_eq!(std::fs::read(model_path(&f)).unwrap(), model[..5_000]);
    assert_eq!(server.requests.load(Ordering::SeqCst), before);

    f.downloads.repair("tiny").unwrap();
    idle(&f).await;
    assert_eq!(std::fs::read(model_path(&f)).unwrap(), model);
    // Only the damaged file was fetched again.
    assert_eq!(server.requests.load(Ordering::SeqCst), before + 1);
    let entry = listed(&f);
    assert!(entry.installed.is_some() && entry.damaged.is_none());
    assert!(refusal(&f).is_none());
    assert!(
        f.downloads.repair("tiny").is_err(),
        "nothing left to repair"
    );
}

#[tokio::test]
async fn a_check_finds_same_size_corruption_and_the_result_survives_a_restart() {
    let (mut f, _server, model) = installed(Behavior::default()).await;
    assert_eq!(check_now(&f), DownloadState::Installed);
    assert!(listed(&f).download.unwrap().message.is_some());

    corrupt(&model_path(&f));
    // The size still matches, so only a check can tell.
    assert!(listed(&f).installed.is_some());
    assert_eq!(check_now(&f), DownloadState::Damaged);
    {
        let events = f.events.lock().unwrap();
        let last = events.last().unwrap();
        assert!(last.message.as_ref().unwrap().contains("tiny.gguf"));
        assert!(events
            .iter()
            .any(|p| p.state == DownloadState::Checking && p.received > 0));
    }
    assert!(model_path(&f).exists(), "a check never deletes");

    f.downloads = Arc::new(reopen(&f));
    let entry = listed(&f);
    assert!(entry.installed.is_none() && entry.damaged.is_some());
    assert!(refusal(&f).is_some());

    f.downloads.repair("tiny").unwrap();
    idle(&f).await;
    assert_eq!(std::fs::read(model_path(&f)).unwrap(), model);
    f.downloads = Arc::new(reopen(&f));
    assert!(listed(&f).installed.is_some());
    assert_eq!(check_now(&f), DownloadState::Installed);
}

#[tokio::test]
async fn a_cancelled_check_changes_nothing_and_excludes_other_work() {
    let (f, _server, _) = installed(Behavior::default()).await;
    corrupt(&model_path(&f));
    let stop = f.downloads.begin_check(&f.model).unwrap();
    for result in [
        f.downloads.check("tiny"),
        f.downloads.start("tiny"),
        f.downloads.repair("tiny"),
        f.downloads.delete("tiny"),
    ] {
        assert!(result.unwrap_err().contains("checking"));
    }
    f.downloads.stop_check("tiny");
    assert_eq!(
        f.downloads.run_check(&f.model, &stop),
        DownloadState::Cancelled
    );
    // Nothing was proven, so the model is as it was and can be checked again.
    let entry = listed(&f);
    assert!(entry.installed.is_some() && entry.damaged.is_none());
    assert_eq!(check_now(&f), DownloadState::Damaged);

    let control = f.downloads.register("tiny");
    assert!(f.downloads.check("tiny").unwrap_err().contains("download"));
    drop(control);
}

#[tokio::test]
async fn a_failed_repair_says_what_happened_and_can_be_resumed() {
    let (f, _server, _) = installed(Behavior {
        status: Some(404),
        ..Behavior::default()
    })
    .await;
    corrupt(&model_path(&f));
    assert_eq!(check_now(&f), DownloadState::Damaged);
    f.downloads.repair("tiny").unwrap();
    idle(&f).await;

    let entry = listed(&f);
    assert!(entry.installed.is_none() && entry.damaged.is_none());
    let download = entry.download.unwrap();
    assert_eq!(download.state, DownloadState::Failed);
    assert!(download.message.unwrap().contains("404"));
    // The intact file is kept, and the model is refused in plain words.
    assert_eq!(download.received, f.model.tokenizer.bytes);
    assert!(refusal(&f).unwrap().contains("isn't fully downloaded"));
}

#[tokio::test]
async fn a_repair_without_enough_storage_reports_it() {
    let (mut f, _server, _) = installed(Behavior::default()).await;
    corrupt(&model_path(&f));
    f.downloads = Arc::new(reopen(&f).with_free_space(|_| Ok(0)));
    assert_eq!(check_now(&f), DownloadState::Damaged);
    let error = f.downloads.repair("tiny").unwrap_err();
    assert!(error.contains("free storage"), "{error}");
    let download = listed(&f).download.unwrap();
    assert_eq!(download.state, DownloadState::Failed);
    assert_eq!(download.message, Some(error));
}

#[tokio::test]
async fn a_failed_load_checks_catalog_models_once_and_leaves_imported_ones_alone() {
    use crate::runtime::FlareNative;
    // The fixture's files are not a real model, so every load fails.
    let (f, _server, _) = installed(Behavior::default()).await;
    let native = FlareNative::new(crate::runtime::ContextRule::Always(2048), None);
    native.set_guard(Arc::new(CatalogGuard(f.downloads.clone())));

    // Where phones put imported files: beside the catalog models' folders.
    let own = ModelFiles {
        model: f.downloads.root.join("own.gguf"),
        tokenizer: f.downloads.root.join("tokenizer.json"),
    };
    std::fs::write(&own.model, b"not a model").unwrap();
    std::fs::write(&own.tokenizer, b"{}").unwrap();
    let events = f.events.lock().unwrap().len();
    let error = native.prepare(own.clone()).await.unwrap_err();
    assert!(!error.contains("damage"), "{error}");
    idle(&f).await;
    assert_eq!(
        f.events.lock().unwrap().len(),
        events,
        "nothing was checked"
    );
    assert_eq!(std::fs::read(&own.model).unwrap(), b"not a model");
    assert!(listed(&f).damaged.is_none());

    // Intact catalog files are checked once, not on every message.
    let error = native.prepare(files(&f)).await.unwrap_err();
    assert!(error.contains("checking the model's files"), "{error}");
    idle(&f).await;
    assert!(listed(&f).installed.is_some());
    let error = native.prepare(files(&f)).await.unwrap_err();
    assert!(!error.contains("checking"), "{error}");
}

#[tokio::test]
async fn a_failed_load_of_a_corrupt_catalog_model_takes_it_out_of_use() {
    use crate::runtime::FlareNative;
    let (f, _server, _) = installed(Behavior::default()).await;
    let native = FlareNative::new(crate::runtime::ContextRule::Always(2048), None);
    native.set_guard(Arc::new(CatalogGuard(f.downloads.clone())));
    corrupt(&model_path(&f));
    let error = native.prepare(files(&f)).await.unwrap_err();
    assert!(error.contains("checking the model's files"), "{error}");
    idle(&f).await;
    assert!(listed(&f).damaged.is_some());
    let loads = native.loads();
    let error = native.prepare(files(&f)).await.unwrap_err();
    assert!(error.contains("Download again"), "{error}");
    assert_eq!(native.loads(), loads, "the engine never opened it");
}

const FULL_DISK_ROOT: &str = "FLARE_TEST_FULL_DISK_ROOT";
fn big_files() -> (Vec<u8>, Vec<u8>) {
    (body(3_000_000, 41), body(1_000, 42))
}
/// The same models folder with a new server, as after opening the app again.
async fn at(root: PathBuf) -> (Fixture, Server) {
    let (model, tokenizer) = big_files();
    let server = serve(both(&model, &tokenizer), Behavior::default()).await;
    let mut f = fixture(entry(&server.base, &model, &tokenizer));
    f.downloads = Arc::new(
        Downloads::new(
            root,
            vec![f.model.clone()],
            reqwest::Client::new(),
            Arc::new(|_: &Progress| {}),
        )
        .with_free_space(|_| Ok(u64::MAX)),
    );
    (f, server)
}
/// Run by the test below, in a process that may only write small files.
#[tokio::test]
#[ignore = "needs a limit on file sizes; run by the test below"]
async fn download_without_room() {
    let Ok(root) = std::env::var(FULL_DISK_ROOT) else {
        return;
    };
    let (f, _server) = at(root.into()).await;
    f.downloads.start("tiny").unwrap();
    idle(&f).await;
    let shown = listed(&f).download.unwrap();
    assert_eq!(shown.state, DownloadState::Failed);
    assert_eq!(
        shown.message.as_deref(),
        Some("Flare couldn't write the download. Check your free storage.")
    );
    assert!(f.downloads.installed("tiny").is_none());
}
/// The system refuses to write partway through, as it does on a full disk
/// (a file size limit is the one way to get that without a disk to fill).
/// The process then ends with the download unfinished, as when the app quits.
#[cfg(unix)]
#[tokio::test]
#[ignore = "starts a process; run by scripts/test-alone.sh"]
async fn a_download_that_runs_out_of_room_says_so_and_resumes_after_reopening() {
    let dir = TempDir::new();
    let root = dir.0.join("models");
    // 2,048 blocks of 512 bytes: a third of the model.
    let child = std::process::Command::new("sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 2048; exec \"$0\" --exact --ignored models::models_tests::download_without_room",
        ])
        .arg(std::env::current_exe().unwrap())
        .env(FULL_DISK_ROOT, &root)
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&child.stdout);
    assert!(child.status.success(), "{output}");
    assert!(output.contains("1 passed"), "{output}");

    let (f, server) = at(root).await;
    let part = f.downloads.partial(&f.model, &f.model.model);
    let kept = Downloads::file_len(&part);
    assert!(kept > 0 && kept < f.model.model.bytes, "{kept}");
    let shown = listed(&f).download.unwrap();
    assert_eq!(shown.state, DownloadState::Paused);
    assert_eq!(
        shown.message.as_deref(),
        Some("The download stopped when Flare closed. Resume to pick up where it left off.")
    );
    assert_eq!(run(&f).await, DownloadState::Installed);
    let asked = server.ranges.lock().unwrap().last().cloned().flatten();
    assert_eq!(asked, Some(kept), "it continued instead of starting over");
    let installed = f.downloads.installed("tiny").unwrap();
    assert_eq!(std::fs::read(installed.model).unwrap(), big_files().0);
}

#[tokio::test]
async fn a_selected_download_whose_file_was_deleted_can_be_downloaded_again() {
    let (f, _server, model) = installed(Behavior::default()).await;
    std::fs::remove_file(model_path(&f)).unwrap();
    assert_eq!(
        refusal(&f).unwrap(),
        "Tiny isn't fully downloaded. Finish the download in Settings."
    );
    assert!(listed(&f).installed.is_none());
    f.downloads.start("tiny").unwrap();
    idle(&f).await;
    assert!(refusal(&f).is_none());
    assert_eq!(std::fs::read(model_path(&f)).unwrap(), model);
}
