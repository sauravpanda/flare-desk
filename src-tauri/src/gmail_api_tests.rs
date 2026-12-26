//! Fetching made-up mail from a made-up Google.
use super::*;
use crate::gmail::tests::{letter, Desk};
use base64::Engine;
use serde_json::json;

fn ids(mail: &[Mail]) -> Vec<&str> {
    mail.iter().map(|m| m.id.as_str()).collect()
}
async fn desk(mail: Vec<Value>) -> Desk {
    let desk = Desk::connected().await;
    *desk.google.mail.lock().unwrap() = mail;
    desk
}

#[tokio::test]
async fn searching_fetches_headers_and_reading_fetches_the_text() {
    let desk = desk(vec![
        letter(
            "a1",
            "Sam Lee <sam@example.com>",
            "Invoice",
            "The invoice is 420 euros.",
        ),
        letter("a2", "Kim <kim@example.com>", "Lunch", "Friday?"),
        letter(
            "a3",
            "Sam Lee <sam@example.com>",
            "Trip",
            "We need the invoice too.",
        ),
    ])
    .await;
    let found = desk
        .gmail
        .search("from:\"sam\" \"invoice\"")
        .await
        .unwrap()
        .mail;
    assert_eq!(ids(&found), ["a1", "a3"]);
    assert_eq!(found[0].from.address, "sam@example.com");
    assert_eq!(found[0].subject, "Invoice");
    assert!(found[0].date > 0);
    // The text isn't fetched to look at a list.
    assert_eq!(desk.google.count("full"), 0);

    let read = desk
        .gmail
        .read(&["a3".into(), "a1".into()])
        .await
        .unwrap()
        .mail;
    assert_eq!(ids(&read), ["a3", "a1"]);
    assert_eq!(read[1].text, "The invoice is 420 euros.");
    assert!(desk
        .gmail
        .search("\"nothing\"")
        .await
        .unwrap()
        .mail
        .is_empty());
}

#[tokio::test]
async fn only_so_much_is_fetched() {
    let many = (0..30).map(|i| letter(&format!("m{i}"), "sam@example.com", "Hi", "text"));
    let desk = desk(many.collect()).await;
    let found = desk.gmail.search("\"text\"").await.unwrap().mail;
    assert_eq!(found.len(), MAX_RESULTS);
    let ids: Vec<String> = found.into_iter().map(|m| m.id).collect();
    assert_eq!(desk.gmail.read(&ids).await.unwrap().mail.len(), MAX_READ);
    assert_eq!(desk.google.count("full"), MAX_READ);
    assert!(desk.gmail.search("").await.is_err());
    assert!(desk.gmail.search(&"x".repeat(501)).await.is_err());
}

#[tokio::test]
async fn an_id_can_not_lead_to_another_address() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    for id in [
        "",
        "../profile",
        "a1?format=raw",
        "a1/attachments/x",
        "ä",
        "a b",
    ] {
        assert!(desk.gmail.read(&[id.into()]).await.unwrap().mail.is_empty());
        assert!(desk.gmail.thread(id).await.is_err());
    }
    assert_eq!(desk.google.count("full") + desk.google.count("thread"), 0);
    // An answer about another message than the one asked for isn't used.
    let other = letter("b2", "sam@example.com", "Hi", "text");
    desk.google.say("message", 200, other);
    assert!(desk
        .gmail
        .read(&["a1".into()])
        .await
        .unwrap()
        .mail
        .is_empty());
}

#[tokio::test]
async fn a_thread_comes_oldest_first_and_without_its_text() {
    let mut second = letter("a2", "me@example.com", "Re: Trip", "Sounds good");
    let mut first = letter("a1", "sam@example.com", "Trip", "Shall we go?");
    second["threadId"] = json!("t1");
    first["threadId"] = json!("t1");
    let desk = desk(vec![second, first]).await;
    let thread = desk.gmail.thread("t1").await.unwrap();
    assert_eq!(ids(&thread), ["a1", "a2"]);
    let gone = desk.gmail.thread("t2").await.err().unwrap();
    assert!(gone.contains("isn’t in Gmail any more"));
}

#[tokio::test]
async fn a_busy_google_is_asked_three_times_at_most() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    let limits = [
        (429, json!({})),
        (503, json!({})),
        (
            403,
            json!({"error": {"errors": [{"reason": "userRateLimitExceeded"}]}}),
        ),
    ];
    for (status, body) in limits {
        let before = desk.google.count("list");
        desk.google.say("list", status, body);
        let error = desk.gmail.search("\"text\"").await.err().unwrap();
        assert_eq!(error, Problem::Busy.to_string());
        assert_eq!(desk.google.count("list") - before, 3);
    }
    // Other refusals aren't repeated, and Google's words aren't passed on.
    let off = json!({"error": {"message": "private words",
        "details": [{"reason": "SERVICE_DISABLED"}]}});
    let before = desk.google.count("list");
    desk.google.say("list", 403, off);
    let error = desk.gmail.search("\"text\"").await.err().unwrap();
    assert_eq!(error, Problem::ApiOff.to_string());
    assert_eq!(desk.google.count("list") - before, 1);
}

#[tokio::test]
async fn a_token_that_ended_early_is_renewed_once() {
    let desk = desk(vec![]).await;
    desk.google.say("list", 401, json!({}));
    let error = desk.gmail.search("\"text\"").await.err().unwrap();
    assert_eq!(error, Problem::Expired.to_string());
    assert_eq!(desk.google.count("list"), 2);
    // One for signing in, and one more.
    assert_eq!(desk.google.count("token"), 2);
    // Settings offers to sign in again then, and Google isn't asked any more.
    assert!(desk.gmail.status().await.unwrap().expired);
    assert!(desk.gmail.search("\"text\"").await.is_err());
    assert_eq!(desk.google.count("list"), 2);
}

#[tokio::test]
async fn huge_broken_and_deleted_messages_do_not_stop_the_others() {
    let huge = letter("a1", "sam@example.com", "Huge", &"x".repeat(5_000_000));
    let mut broken = letter("a2", "sam@example.com", "Broken", "");
    broken["payload"]["body"]["data"] = json!("%%% not base64");
    broken["snippet"] = json!("");
    let fine = letter("a3", "sam@example.com", "Fine", "text");
    // Nested deeper than JSON is read.
    let mut deep = letter("a4", "sam@example.com", "Deep", "text");
    let headers = deep["payload"]["headers"].clone();
    for _ in 0..70 {
        deep["payload"] = json!({"mimeType": "multipart/mixed", "parts": [deep["payload"]]});
    }
    deep["payload"]["headers"] = headers;
    let desk = desk(vec![huge, broken, fine, deep]).await;
    for (asked, given, missing) in [
        (["a1", "a2", "a3"], vec!["a2", "a3"], 1),
        (["a4", "a3", "a9"], vec!["a3"], 2),
    ] {
        let read = desk.gmail.read(&asked.map(String::from)).await.unwrap();
        assert_eq!((ids(&read.mail), read.missing), (given, missing));
        assert!(read.mail[0].id == "a3" || read.mail[0].text.is_empty() && read.mail[0].cut);
    }
    // An answer that isn't what it should be.
    desk.google.say("list", 200, json!(["what"]));
    assert!(desk.gmail.search("\"text\"").await.unwrap().mail.is_empty());
}

#[tokio::test]
async fn a_mail_that_takes_long_to_clean_holds_nothing_up() {
    let formats: String = (0..450).map(|i| format!("<b a{i}>")).collect();
    let html = format!("{formats}{}", "<p>x".repeat(1200));
    let data = base64::engine::general_purpose::URL_SAFE.encode(html);
    let part = json!({"mimeType": "text/html", "body": {"data": data}});
    let mut slow = letter("a1", "Sam <sam@example.com>", "Plan", "x");
    slow["payload"]["mimeType"] = json!("multipart/mixed");
    slow["payload"]["parts"] = json!(vec![part; 90]);
    let desk = desk(vec![slow]).await;
    let gmail = desk.gmail.clone();
    let reading = tokio::spawn(async move { gmail.read(&["a1".into()]).await });
    // This only goes on while the cleaning doesn't hold the only thread.
    let mut longest = Duration::ZERO;
    while !reading.is_finished() {
        let before = std::time::Instant::now();
        tokio::time::sleep(Duration::from_millis(5)).await;
        longest = longest.max(before.elapsed());
    }
    assert!(reading.await.unwrap().unwrap().mail[0].cut);
    assert!(longest < Duration::from_secs(1), "{longest:?}");
}
