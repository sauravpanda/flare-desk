//! Closing the chat window must not end a task the host is carrying out.
use super::*;
use crate::{
    runtime::{FakeRuntime, Runtime},
    store::{defaults, Store},
};
use std::time::Duration;

#[tokio::test]
async fn closing_the_window_during_a_task_keeps_the_host_working() {
    let path = std::env::temp_dir().join(format!("desk-window-{}.sqlite", id()));
    let runtime: Arc<dyn Runtime> = Arc::new(FakeRuntime {
        events: vec![GenerationEvent::Text("Finished anyway".into())],
        delay_ms: 200,
        confirmed_cancel: true,
        error: None,
    });
    let managed = ManagedHost(Host::new(Store::open(&path).unwrap(), runtime));
    let host = managed.get().unwrap();
    assert!(!working(&managed), "an idle window closes as usual");
    let task = host
        .submit(Submit {
            idempotency_key: id(),
            retry_of: None,
            grant_id: None,
            settings: defaults(),
            conversation: Conversation {
                id: id(),
                title: "Closing".into(),
                updated_at: now(),
                messages: vec![Message::new("user", "Hello".into())],
            },
        })
        .unwrap();
    // The close request is refused, and asking cancels nothing.
    assert!(working(&managed));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while working(&managed) {
        assert!(std::time::Instant::now() < deadline, "the task never ended");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let done = host.snapshot().unwrap();
    assert_eq!(done.tasks[0].id, task.id);
    assert_eq!(done.tasks[0].state, Status::Completed);
    assert_eq!(done.tasks[0].cancellation, "none");
    let reply = done.conversations[0].messages.last().unwrap();
    assert_eq!(reply.content, "Finished anyway");
    drop(managed);
    for suffix in ["sqlite", "sqlite-wal", "sqlite-shm", "host-lock"] {
        let _ = std::fs::remove_file(path.with_extension(suffix));
    }
}
/// Storage that never opened has no task to protect: the window must close.
#[test]
fn a_host_that_failed_to_start_never_holds_the_window() {
    assert!(!working(&ManagedHost(Err("Task storage is full".into()))));
}
