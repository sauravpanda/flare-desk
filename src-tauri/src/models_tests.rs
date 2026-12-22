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
    assert!(partials(&f).is_empty(), "the bad file is deleted");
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
    let part = f.downloads.partial(&f.model.model);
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
    let part = f.downloads.partial(&f.model.model);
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
    let part = f.downloads.partial(&f.model.model);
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
