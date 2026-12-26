//! The HTTP adapter against a server that streams while it generates, as
//! `flare-server` does since flarellm#575. The ignored test runs the same
//! checks on a real server.
use crate::{
    contract::*,
    host::Host,
    runtime::FlareHttp,
    store::{defaults, Store},
};
use std::{
    future::Future,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Desk {
    host: Arc<Host>,
    path: PathBuf,
}
impl Desk {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("desk-http-{}.sqlite", id()));
        let host = Host::new(Store::open(&path).unwrap(), Arc::new(FlareHttp)).unwrap();
        Self { host, path }
    }
    /// Sends a message, waiting out the moment a finished worker needs to exit.
    async fn ask(&self, endpoint: &str, prompt: &str) -> String {
        let input = Submit {
            idempotency_key: id(),
            retry_of: None,
            grant_id: None,
            settings: Settings {
                endpoint: endpoint.into(),
                runtime: RuntimeKind::Http,
                ..defaults()
            },
            conversation: Conversation {
                id: id(),
                title: "Streaming".into(),
                updated_at: now(),
                messages: vec![Message::new("user", prompt.into())],
            },
        };
        let mut task = None;
        self.until("the previous worker exits", || {
            match self.host.submit(input.clone()) {
                Ok(accepted) => task = Some(accepted.id),
                Err(error) => assert!(error.contains("already running"), "{error}"),
            }
            task.is_some()
        })
        .await;
        task.unwrap()
    }
    fn task(&self, id: &str) -> Task {
        let tasks = self.host.snapshot().unwrap().tasks;
        tasks.into_iter().find(|task| task.id == id).unwrap()
    }
    fn reply(&self, id: &str) -> String {
        let conversation = self.task(id).conversation_id;
        let conversations = self.host.snapshot().unwrap().conversations;
        let c = conversations.iter().find(|c| c.id == conversation);
        c.unwrap().messages.last().unwrap().content.clone()
    }
    async fn until(&self, what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !check() {
            assert!(Instant::now() < deadline, "Timed out waiting until {what}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
    async fn settled(&self, id: &str) -> Task {
        self.until("the task settles", || !self.task(id).state.active())
            .await;
        self.task(id)
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.path.with_extension("host-lock"));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

/// Serves connections one at a time, handing each to `reply` after its request.
async fn serve<F, R>(reply: F) -> String
where
    F: Fn(usize, TcpStream) -> R + Send + 'static,
    R: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        for index in 0.. {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            // The whole body has arrived once its JSON parses.
            loop {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                if let Ok(body) = serde_json::from_str::<serde_json::Value>(body) {
                    // Left out, the server would use its own 1.1.
                    assert_eq!(body["repeat_penalty"], 1.0);
                    break;
                }
                if n == 0 {
                    break;
                }
            }
            reply(index, stream).await;
        }
    });
    endpoint
}
async fn start(stream: &mut TcpStream) {
    let head =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
    stream.write_all(head.as_bytes()).await.unwrap();
}
async fn chunk(stream: &mut TcpStream, bytes: &[u8]) {
    let mut out = format!("{:x}\r\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\r\n");
    stream.write_all(&out).await.unwrap();
    stream.flush().await.unwrap();
}
fn delta(text: &str) -> String {
    let event = serde_json::json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]});
    format!("data: {event}\n\n")
}
const END: &str =
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

#[tokio::test]
async fn text_is_saved_while_the_server_is_still_generating() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let opened = gate.clone();
    let endpoint = serve(move |_, mut stream| {
        let gate = opened.clone();
        async move {
            start(&mut stream).await;
            chunk(&mut stream, delta("One").as_bytes()).await;
            // Nothing more until the test has seen the first token.
            gate.notified().await;
            // The rest splits inside the four bytes of the emoji.
            let rest = delta(" 🌱 two");
            let split = rest.find('🌱').unwrap() + 2;
            chunk(&mut stream, &rest.as_bytes()[..split]).await;
            tokio::time::sleep(Duration::from_millis(30)).await;
            chunk(&mut stream, &rest.as_bytes()[split..]).await;
            chunk(&mut stream, END.as_bytes()).await;
        }
    })
    .await;
    let desk = Desk::new();
    let task = desk.ask(&endpoint, "Count").await;
    desk.until("the first token is saved", || desk.reply(&task) == "One")
        .await;
    assert_eq!(desk.task(&task).state, Status::Running);
    gate.notify_one();
    assert_eq!(desk.settled(&task).await.state, Status::Completed);
    assert_eq!(desk.reply(&task), "One 🌱 two");
}

#[tokio::test]
async fn a_reply_the_server_cut_off_is_marked_and_a_finished_one_is_not() {
    for reason in ["length", "stop"] {
        let endpoint = serve(move |_, mut stream| async move {
            start(&mut stream).await;
            chunk(&mut stream, delta("He looked at the sea, and").as_bytes()).await;
            chunk(&mut stream, END.replace("stop", reason).as_bytes()).await;
        })
        .await;
        let desk = Desk::new();
        let task = desk.ask(&endpoint, "Tell me a story").await;
        assert_eq!(desk.settled(&task).await.state, Status::Completed);
        let conversation = &desk.host.snapshot().unwrap().conversations[0];
        let reply = conversation.messages.last().unwrap();
        assert_eq!(reply.content, "He looked at the sea, and");
        assert_eq!(reply.cut_off, reason == "length");
    }
}

#[tokio::test]
async fn stopping_closes_the_request_without_claiming_the_server_stopped() {
    // One stop while text arrives, one while the server still reads the prompt
    // and has not answered at all.
    for streaming in [true, false] {
        let (closed_tx, mut closed) = tokio::sync::mpsc::unbounded_channel();
        let (asked_tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let endpoint = serve(move |index, mut stream| {
            let (closed, asked) = (closed_tx.clone(), asked_tx.clone());
            async move {
                asked.send(()).unwrap();
                if index == 0 {
                    if streaming {
                        start(&mut stream).await;
                        chunk(&mut stream, delta("Partial").as_bytes()).await;
                    }
                    // Reading ends only when the client closes the connection.
                    let _ = stream.read(&mut [0; 16]).await;
                    closed.send(()).unwrap();
                    return;
                }
                start(&mut stream).await;
                chunk(&mut stream, (delta("Second") + END).as_bytes()).await;
            }
        })
        .await;
        let desk = Desk::new();
        let first = desk.ask(&endpoint, "Long story").await;
        asked.recv().await.unwrap();
        if streaming {
            desk.until("text arrives", || desk.reply(&first) == "Partial")
                .await;
        }
        desk.host.cancel(&first).unwrap();
        let stopped = desk.settled(&first).await;
        assert_eq!(stopped.state, Status::Interrupted);
        assert_eq!(
            stopped.cancellation,
            "client-disconnected-backend-unconfirmed"
        );
        tokio::time::timeout(Duration::from_secs(30), closed.recv())
            .await
            .expect("the stopped request stays open")
            .unwrap();
        let second = desk.ask(&endpoint, "Again").await;
        assert_eq!(desk.settled(&second).await.state, Status::Completed);
        assert_eq!(desk.reply(&second), "Second");
    }
}

#[tokio::test]
async fn failures_show_the_servers_reason() {
    let busy = r#"{"error":{"message":"Model is busy","type":"server_busy","code":503}}"#;
    let long = format!(r#"{{"error":{{"message":"{}"}}}}"#, "x".repeat(5000));
    for (status, body, expected) in [
        (
            "503 Service Unavailable",
            busy.to_string(),
            "Flare: Model is busy",
        ),
        ("500 Oops", "<html>".into(), "Flare returned HTTP 500."),
        ("500 Oops", long, &*format!("Flare: {}…", "x".repeat(300))),
        // After streaming starts, an error arrives as an event.
        (
            "200 OK",
            "data: {\"error\":{\"message\":\"Model rejected the input\"}}\n\ndata: [DONE]\n\n"
                .into(),
            "Flare: Model rejected the input",
        ),
    ] {
        let endpoint = serve(move |_, mut stream| {
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            async move { stream.write_all(response.as_bytes()).await.unwrap() }
        })
        .await;
        let desk = Desk::new();
        let task = desk.ask(&endpoint, "Hello").await;
        let task = desk.settled(&task).await;
        assert_eq!(task.state, Status::Failed);
        assert_eq!(task.error.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn a_server_that_is_not_flare_or_has_no_model_is_explained() {
    let other = "Something other than a Flare server answered at this address. Check the server address in Settings.";
    let page = "<html>Hello</html>";
    let no_model = r#"{"error":{"message":"No model loaded. Start the server with --model <path>","code":"model_not_loaded"}}"#;
    for (head, body, expected) in [
        ("404 Not Found\r\nContent-Type: text/html", page, other),
        ("403 Forbidden", "", other),
        ("501 Unsupported method", page, other),
        ("200 OK\r\nContent-Type: text/html", page, other),
        ("200 OK\r\nContent-Type: application/json", "{}", other),
        (
            "503 Service Unavailable\r\nContent-Type: application/json",
            no_model,
            "Flare: No model loaded. Start the server with --model <path>",
        ),
    ] {
        let endpoint = serve(move |_, mut stream| {
            let response = format!(
                "HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            async move { stream.write_all(response.as_bytes()).await.unwrap() }
        })
        .await;
        let desk = Desk::new();
        let task = desk.ask(&endpoint, "Hello").await;
        let task = desk.settled(&task).await;
        assert_eq!(task.state, Status::Failed);
        assert_eq!(task.error.as_deref(), Some(expected), "{head}");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_is_explained() {
    let reached = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = reached.clone();
    let elsewhere = serve(move |_, _| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async {}
    })
    .await;
    for status in [301, 302, 307, 308] {
        let elsewhere = elsewhere.clone();
        let endpoint = serve(move |_, mut stream| {
            let response = format!(
                "HTTP/1.1 {status} Moved\r\nLocation: {elsewhere}/v1/chat/completions\r\nContent-Length: 0\r\n\r\n"
            );
            async move { stream.write_all(response.as_bytes()).await.unwrap() }
        })
        .await;
        let desk = Desk::new();
        let task = desk.ask(&endpoint, "Hello").await;
        let error = desk.settled(&task).await.error.unwrap();
        assert!(error.contains("points somewhere else"), "{error}");
        assert!(error.contains("on this computer"), "{error}");
    }
    assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_server_that_is_not_running_is_explained() {
    // A port that was free a moment ago.
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let desk = Desk::new();
    let task = desk.ask(&endpoint, "Hello").await;
    assert_eq!(
        desk.settled(&task).await.error.as_deref(),
        Some("Could not reach Flare. Start your local server and check Settings.")
    );
}

#[test]
fn only_a_server_on_this_computer_is_accepted() {
    for address in [
        "http://192.168.1.20:8080",
        "http://flare.local:8080",
        "http://127.0.0.1.example.com",
        "http://127.0.0.1@example.com",
        "https://127.0.0.1:8080",
        "not an address",
    ] {
        assert_eq!(
            crate::runtime::endpoint(address).unwrap_err(),
            "Use a local HTTP address, such as http://127.0.0.1:8080.",
            "{address}"
        );
    }
    let local = crate::runtime::endpoint("http://localhost:8080/v1/").unwrap();
    assert_eq!(local, "http://localhost:8080");
}

/// Checks a running server, for example:
/// `FLARE_SERVER_URL=http://127.0.0.1:8080 cargo test -- --ignored --nocapture a_real_flare_server`
#[tokio::test]
#[ignore = "needs a running flare-server in FLARE_SERVER_URL"]
async fn a_real_flare_server_streams_and_frees_the_model_after_a_stop() {
    let endpoint = std::env::var("FLARE_SERVER_URL").expect("set FLARE_SERVER_URL");
    let desk = Desk::new();
    let story = "Write a very long story about a gardener, with emoji.";
    // How long an idle server takes to answer.
    let started = Instant::now();
    let task = desk.ask(&endpoint, story).await;
    desk.until("the first text", || !desk.reply(&task).is_empty())
        .await;
    let idle = started.elapsed();
    let mut growth = vec![desk.reply(&task).len()];
    desk.until("the reply grows", || {
        let length = desk.reply(&task).len();
        if length > *growth.last().unwrap() {
            growth.push(length);
        }
        growth.len() > 10 || !desk.task(&task).state.active()
    })
    .await;
    println!("first text after {idle:?}; saved lengths {growth:?}");
    assert!(growth.len() > 10, "the reply arrived all at once");
    assert_eq!(desk.task(&task).state, Status::Running);

    let long = "The gardener planted a tree by the river. ".repeat(60);
    for (what, prompt) in [
        ("while replying", story),
        ("while reading a prompt", &*long),
    ] {
        if what == "while reading a prompt" {
            let task = desk.ask(&endpoint, prompt).await;
            tokio::time::sleep(idle / 2).await;
            assert_eq!(desk.reply(&task), "", "stopped too late to test this");
            desk.host.cancel(&task).unwrap();
        } else {
            desk.host.cancel(&task).unwrap();
        }
        let stopped = Instant::now();
        let next = desk.ask(&endpoint, story).await;
        desk.until("the next reply starts", || !desk.reply(&next).is_empty())
            .await;
        let wait = stopped.elapsed();
        println!("stopped {what}: next reply after {wait:?}");
        desk.host.cancel(&next).unwrap();
        desk.settled(&next).await;
        // A server still working on the stopped request would hold the model
        // for the rest of its 512 tokens.
        assert!(wait < idle * 3 + Duration::from_secs(1), "{wait:?}");
    }
    for task in desk.host.snapshot().unwrap().tasks {
        assert_eq!(task.state, Status::Interrupted);
        assert_eq!(task.cancellation, "client-disconnected-backend-unconfirmed");
    }
}
