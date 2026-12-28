//! Fetching made-up mail from a made-up server.
use super::*;
use crate::gmail::tests::{failed, given, letter, Desk};

fn ids(mail: &[Mail]) -> Vec<&str> {
    mail.iter().map(|m| m.id.as_str()).collect()
}
fn place(id: &str) -> Place {
    (id.into(), format!("t{id}"))
}
async fn desk(mail: Vec<Value>) -> Desk {
    let desk = Desk::connected().await;
    *desk.google.mail.lock().unwrap() = mail;
    desk
}
fn any(_: &Mail) -> bool {
    true
}
async fn search(desk: &Desk) -> Result<Fetched, String> {
    desk.gmail.search("\"text\"", View::Some, &any).await
}

#[tokio::test]
async fn searching_fetches_previews_and_reading_fetches_the_text() {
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
        .search("from:\"sam\" \"invoice\"", View::Some, &any);
    let found = found.await.unwrap();
    assert_eq!(ids(&found.mail), ["a1", "a3"]);
    assert_eq!((found.missing, found.withheld), (0, 0));
    assert!(!found.more && found.partly.is_empty());
    assert_eq!(found.mail[0].from.name, "Sam Lee");
    assert_eq!(found.mail[0].from.address, "sam@example.com");
    assert_eq!(found.mail[0].subject, "Invoice");
    assert_eq!(found.mail[0].thread, "ta1");
    assert!(found.mail[0].date > 0);
    // The text isn't fetched to look at a list.
    assert_eq!(desk.google.count("full"), 0);

    let read = desk.gmail.read(&[place("a3"), place("a1")]).await.unwrap();
    assert_eq!(ids(&read.mail), ["a3", "a1"]);
    assert_eq!(read.mail[1].text, "The invoice is 420 euros.");
    let nothing = desk
        .gmail
        .search("\"nothing\"", View::Some, &any)
        .await
        .unwrap();
    assert!(nothing.mail.is_empty() && nothing.missing == 0);
}

#[tokio::test]
async fn only_so_much_is_fetched() {
    let many = (0..30).map(|i| letter(&format!("m{i}"), "sam@example.com", "Hi", "text"));
    let desk = desk(many.collect()).await;
    let found = search(&desk).await.unwrap().mail;
    assert_eq!(found.len(), MAX_RESULTS);
    let places: Vec<_> = found.into_iter().map(|m| (m.id, m.thread)).collect();
    assert_eq!(desk.gmail.read(&places).await.unwrap().mail.len(), MAX_READ);
    assert_eq!(desk.google.count("full"), MAX_READ);
    assert!(desk.gmail.search("", View::Some, &any).await.is_err());
    let long = "x".repeat(501);
    assert!(desk.gmail.search(&long, View::Some, &any).await.is_err());

    // Also if the server gives more than it was asked for.
    let thread = |i: usize| {
        let messages: Vec<_> = (0..50)
            .map(|j| json!({"id": format!("a{i}x{j}")}))
            .collect();
        json!({"id": format!("t{i}"), "messages": messages})
    };
    let threads: Vec<_> = (0..100).map(thread).collect();
    let page = given(&json!({ "threads": threads }));
    desk.google.say("list", 200, page);
    let found = search(&desk).await.unwrap();
    assert_eq!(found.mail.len(), MAX_RESULTS * MAX_SHOWN);
    assert!(found.partly.len() == MAX_RESULTS && found.more);
    // The last ones, as the newest are last.
    assert_eq!(found.mail[0].id, "a0x49");
    let long: Vec<_> = (0..500).map(|j| json!({"id": format!("a{j}")})).collect();
    let long = given(&json!({"id": "tm1", "messages": long}));
    desk.google.say("thread", 200, long);
    let thread = desk.gmail.thread("tm1").await.unwrap();
    assert_eq!((thread.mail.len(), thread.count), (MAX_THREAD, 500));
    assert_eq!(thread.mail.last().unwrap().id, "a499");
}

#[tokio::test]
async fn an_id_is_checked_before_it_is_sent_and_when_it_comes_back() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    for id in ["", "../profile", "a1?format=raw", "a1/x", "ä", "a b"] {
        let read = desk.gmail.read(&[(id.into(), "t1".into())]).await.unwrap();
        assert!(read.mail.is_empty() && read.missing == 1);
        let read = desk.gmail.read(&[("a1".into(), id.into())]).await.unwrap();
        assert!(read.mail.is_empty());
        assert!(desk.gmail.thread(id).await.is_err());
        // One that leads elsewhere isn't kept from a search either.
        let page = json!({"threads": [{"id": id, "messages": [{"id": "a1"}]},
            {"id": "t1", "messages": [{ "id": id }]}]});
        desk.google.say("list", 200, given(&page));
        let found = search(&desk).await.unwrap();
        assert_eq!((found.mail.len(), found.missing), (0, 2));
    }
    assert_eq!(desk.google.count("full") + desk.google.count("thread"), 0);
    // An answer about another message than the one asked for isn't used.
    let other = letter("b2", "sam@example.com", "Hi", "text");
    desk.google.say("message", 200, given(&other));
    assert_eq!(desk.gmail.read(&[place("a1")]).await.unwrap().missing, 1);
    let other = json!({"id": "tb2", "messages": [other]});
    desk.google.say("thread", 200, given(&other));
    assert!(desk.gmail.thread("ta1").await.is_err());
}

#[tokio::test]
async fn a_thread_comes_oldest_first_and_without_its_text() {
    let mut second = letter("a2", "me@example.com", "Re: Trip", "Sounds good");
    let mut first = letter("a1", "sam@example.com", "Trip", "Shall we go?");
    second["threadId"] = json!("t1");
    first["threadId"] = json!("t1");
    let desk = desk(vec![second, first]).await;
    let thread = desk.gmail.thread("t1").await.unwrap();
    assert_eq!((ids(&thread.mail), thread.count), (vec!["a1", "a2"], 2));
    let last = desk
        .gmail
        .search("\"trip\"", View::Last, &any)
        .await
        .unwrap();
    assert_eq!(ids(&last.mail), ["a2"]);
    let gone = desk.gmail.thread("t2").await.err().unwrap();
    assert!(gone.contains("isn’t in Gmail any more"));
}

#[tokio::test]
async fn an_empty_page_is_not_the_end() {
    let desk = desk(vec![]).await;
    let page = |next: Value| {
        let omitted = json!({"omittedReasonCounts": [{"reason": "SPAM", "omittedCount": 2}]});
        given(&json!({"nextPageToken": next, "omittedContent": omitted}))
    };
    desk.google.say("list", 200, page(json!("next")));
    let found = search(&desk).await.unwrap();
    assert_eq!(desk.google.count("list"), MAX_PAGES);
    assert_eq!(desk.google.last("list")["pageToken"], "next");
    assert!(found.mail.is_empty() && found.more);
    assert_eq!(found.withheld, 2 * MAX_PAGES as u64);
    // One that can't be sent back still says that there are more.
    for (odd, more) in [
        (json!(""), false),
        (Value::Null, false),
        (json!(5), true),
        (json!({"next": "x"}), true),
        (json!("x".repeat(3000)), true),
    ] {
        let before = desk.google.count("list");
        desk.google.say("list", 200, page(odd));
        assert_eq!(search(&desk).await.unwrap().more, more);
        assert_eq!(desk.google.count("list") - before, 1);
    }
}

#[tokio::test]
async fn what_was_kept_back_counts_whatever_its_form() {
    let desk = desk(vec![]).await;
    let counts = |counts: Value| json!({"omittedContent": {"omittedReasonCounts": counts}});
    for (page, withheld) in [
        (json!({}), 0),
        (json!({"omittedContent": {}}), 1),
        (counts(json!([])), 1),
        (
            counts(json!([{"reason": "NEW_REASON"}, {"omittedCount": "4"}])),
            5,
        ),
        (
            counts(json!([{"omittedCount": u64::MAX}, {"omittedCount": 9}])),
            u64::MAX,
        ),
        (counts(json!([{"omittedCount": -3}])), 1),
    ] {
        desk.google.say("list", 200, given(&page));
        assert_eq!(search(&desk).await.unwrap().withheld, withheld, "{page}");
    }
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
        (200, failed("RESOURCE_EXHAUSTED", "RATE_LIMIT_EXCEEDED")),
    ];
    for (status, body) in limits {
        let before = desk.google.count("list");
        desk.google.say("list", status, body);
        let error = search(&desk).await.err().unwrap();
        assert_eq!(error, Problem::Busy.to_string());
        assert_eq!(desk.google.count("list") - before, 3);
    }
    // Other refusals aren't repeated, and Google's words aren't passed on.
    let off = json!({"error": {"message": "private words",
        "details": [{"reason": "SERVICE_DISABLED"}]}});
    let before = desk.google.count("list");
    desk.google.say("list", 403, off);
    let error = search(&desk).await.err().unwrap();
    assert_eq!(error, Problem::ApiOff.to_string());
    assert_eq!(desk.google.count("list") - before, 1);
}

#[tokio::test]
async fn a_token_that_ended_early_is_renewed_once() {
    let desk = desk(vec![]).await;
    desk.google.say("list", 401, json!({}));
    let error = search(&desk).await.err().unwrap();
    // Google gives the same answer for a client without the mark.
    assert_eq!(error, Problem::NotAccepted.to_string());
    assert_eq!(desk.google.count("list"), 2);
    // One for signing in, and one more.
    assert_eq!(desk.google.count("token"), 2);
    // Settings offers to sign in again then, and Google isn't asked any more.
    let status = desk.gmail.status().await.unwrap();
    assert!(status.expired && status.problem == Some(error.clone()));
    assert_eq!(search(&desk).await.err(), Some(error));
    assert_eq!(desk.google.count("list"), 2);
}

#[tokio::test]
async fn huge_broken_and_deleted_messages_do_not_stop_the_others() {
    let huge = letter("a1", "sam@example.com", "Huge", &"x".repeat(5_300_000));
    let mut broken = letter("a2", "sam@example.com", "Broken", "");
    broken["plaintextBody"] = json!({"not": "a text"});
    broken["snippet"] = json!("before");
    let fine = letter("a3", "sam@example.com", "Fine", "text");
    // Nested deeper than JSON is read.
    let mut deep = letter("a4", "sam@example.com", "Deep", "text");
    for _ in 0..130 {
        deep["more"] = json!([deep["more"]]);
    }
    let desk = desk(vec![huge, broken, fine, deep]).await;
    for (asked, found, missing) in [
        (["a1", "a2", "a3"], vec!["a2", "a3"], 1),
        (["a4", "a3", "a9"], vec!["a3"], 2),
    ] {
        let read = desk.gmail.read(&asked.map(place)).await.unwrap();
        assert_eq!((ids(&read.mail), read.missing), (found, missing));
        assert!(read.mail[0].id == "a3" || read.mail[0].cut);
    }
    // A tool that failed without a reason that is known here.
    desk.google
        .say("message", 200, failed("INVALID_ARGUMENT", "x"));
    assert_eq!(desk.gmail.read(&[place("a3")]).await.unwrap().missing, 1);
}

#[tokio::test]
async fn an_answer_in_another_form_is_not_taken_for_nothing_found() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    let mut other = given(&json!({}));
    other["id"] = json!(2);
    let mut unknown = given(&json!({}));
    unknown["result"]["resultType"] = json!("task");
    let text =
        |text: &str| json!({"id": 1, "result": {"content": [{"type": "text", "text": text}]}});
    for answer in [
        json!(["what"]),
        json!({}),
        json!({"id": 1}),
        json!({"id": 1, "result": {}}),
        json!({"id": 1, "result": {"content": []}}),
        json!({"id": 1, "error": {"code": -32600, "message": "text-from-google"}}),
        text("No results."),
        text("[]"),
        given(&json!([])),
        // What isn't an object has nothing to take out of it.
        json!({"id": 1, "result": ["x"]}),
        json!({"id": 1, "result": "x"}),
        json!({"id": 1, "result": 5}),
        json!({"id": 1, "result": true}),
        // Something else than an empty result.
        given(&json!({"error": {"message": "text-from-google"}})),
        given(&json!({"error": "text-from-google"})),
        given(&json!({"threads": [], "error": {"code": 500}})),
        given(&json!({"message": "text-from-google"})),
        given(&json!({"Threads": []})),
        given(&json!({"threads": null})),
        given(&json!({"threads": "none"})),
        given(&json!({"threads": {"id": "t1"}})),
        failed("UNKNOWN", ""),
        other,
        unknown,
    ] {
        desk.google.say("list", 200, answer.clone());
        let error = search(&desk).await.err();
        assert_eq!(error, Some(Problem::Unexpected.to_string()), "{answer}");
    }
    // An error in there that is known here is told as what it is.
    let blocked = json!({"error": {"details": [{"reason": "AdminPolicyBlock"}]}});
    desk.google.say("list", 200, given(&blocked));
    let error = search(&desk).await.err();
    assert_eq!(error, Some(Problem::Administrator.to_string()));
    // An empty object is what Google documents for it.
    let other = json!({"resultCountEstimate": "0", "nextPageToken": ""}).to_string();
    for nothing in ["{}", &other] {
        desk.google.say("list", 200, text(nothing));
        assert!(search(&desk).await.unwrap().mail.is_empty());
    }
}

#[test]
fn the_answer_is_found_among_events() {
    let answer = json!({"id": 1, "result": {}});
    let read = |events: &[u8]| {
        let mut reader = Events::default();
        reader.next(events).or_else(|| reader.next(b"\n\n"))
    };
    let found = |events: &str| {
        // However it is cut into parts.
        let mut reader = Events::default();
        let mut bytes = events.as_bytes().chunks(1).chain([&b"\n\n"[..]]);
        read(events.as_bytes()) == Some(answer.clone())
            && bytes.find_map(|part| reader.next(part)) == Some(answer.clone())
    };
    for events in [
        "data: {\"id\": 1, \"result\": {}}",
        "data:{\"id\":1,\ndata:\"result\":{}}\n\n",
        ": hello\r\nevent: message\r\nid: 7\r\ndata: {\"id\":1,\"result\":{}}\r\n\r\n",
        "data: {\"id\":1,\"method\":\"ping\"}\n\ndata: {\"id\":1,\"result\":{}}\n\n",
        "data: nonsense\n\ndata: {\"id\":2,\"result\":{}}\n\ndata: {\"id\":1,\"result\":{}}\n\n",
    ] {
        assert!(found(events), "{events}");
    }
    for events in [
        "",
        "data",
        "data:\n\n",
        "{\"id\":1,\"result\":{}}",
        "data: {\"id\":\"1\"}\n\n",
        "data: {\"id\":1}\n\n",
    ] {
        assert!(read(events.as_bytes()).is_none(), "{events}");
    }
    assert!(read(b"data: \xff\n\n").is_none());
    // Many small ones take no longer than a large one.
    let before = std::time::Instant::now();
    assert!(read("data: 1\n\n".repeat(MAX_ANSWER / 9).as_bytes()).is_none());
    assert!(before.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn a_redirect_gets_neither_the_question_nor_the_token() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    for status in [301, 302, 307, 308] {
        desk.google.say("list", status, json!({}));
        let error = search(&desk).await.err();
        assert_eq!(error, Some(Problem::Unexpected.to_string()));
    }
    assert_eq!(desk.google.count("list"), 4);
    assert_eq!(desk.google.count("revoke"), 0);
}

#[tokio::test]
async fn a_mail_that_takes_long_to_clean_holds_nothing_up() {
    let formats: String = (0..450).map(|i| format!("<b a{i}>")).collect();
    let mut slow = letter("a1", "Sam <sam@example.com>", "Plan", "x");
    slow["htmlBody"] = json!(format!("{formats}{}", "<p>x".repeat(100_000)));
    let desk = desk(vec![slow]).await;
    let gmail = desk.gmail.clone();
    let reading = tokio::spawn(async move { gmail.read(&[place("a1")]).await });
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

#[tokio::test]
async fn nothing_is_awaited_after_the_answer() {
    let desk = desk(vec![]).await;
    let page = json!({"threads": [{"id": "t1", "messages": [{"id": "a1"}]}]});
    // A request of the server's with the same number isn't the answer.
    let other = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let events = format!("data: {other}\n\ndata: {}\n\n", given(&page));
    desk.google.stream(&events);
    let found = tokio::time::timeout(Duration::from_secs(10), search(&desk)).await;
    assert_eq!(ids(&found.expect("it waited").unwrap().mail), ["a1"]);
}

#[tokio::test]
async fn an_email_that_comes_twice_counts_once() {
    let mut mail = letter("a1", "sam@example.com", "Hi", "text");
    mail["threadId"] = json!("t1");
    let desk = desk(vec![mail]).await;
    let mail = |id: &str| json!({ "id": id });
    let page = json!({"threads": [
        {"id": "t1", "messageCount": 2, "messages": [mail("a1"), mail("a1"), mail("a2")]},
        {"id": "t1", "messages": [mail("a3")]},
        // Says fewer than it shows.
        {"id": "t2", "messageCount": 1,
            "messages": [mail("b1"), mail("b2"), mail("b3"), mail("b4"), mail("b5"), mail("b6")]}]});
    desk.google.say("list", 200, given(&page));
    let found = search(&desk).await.unwrap();
    assert_eq!(ids(&found.mail), ["a2", "a1", "b6", "b5", "b4", "b3", "b2"]);
    assert_eq!(found.partly, ["t2"]);
    let thread = json!({"id": "t1", "messages": [mail("a1"), mail("a1"), mail("a2")],
        "omittedContent": {"omittedReasonCounts": [{"omittedCount": 2}]}});
    desk.google.say("thread", 200, given(&thread));
    let thread = desk.gmail.thread("t1").await.unwrap();
    assert_eq!(ids(&thread.mail), ["a1", "a2"]);
    assert_eq!((thread.count, thread.withheld), (2, 2));
}

#[tokio::test]
async fn a_conversation_is_completed_only_if_nothing_shown_fits() {
    let mails = (1..=9).rev().map(|i| {
        let mut mail = letter(&format!("a{i}"), "sam@example.com", "Trip", "text");
        mail["threadId"] = json!("t1");
        mail
    });
    let desk = desk(mails.collect()).await;
    let search = |fits: fn(&Mail) -> bool| {
        let gmail = desk.gmail.clone();
        async move { gmail.search("\"text\"", View::Some, &fits).await.unwrap() }
    };
    let found = search(|mail| mail.id == "a7").await;
    assert_eq!((ids(&found.mail), found.partly.len()), (vec!["a7"], 1));
    assert_eq!(desk.google.count("thread"), 0);
    let found = search(|mail| mail.id == "a1" || mail.id == "a2").await;
    // The newest first, as in the search.
    assert_eq!(
        (ids(&found.mail), found.partly.len()),
        (vec!["a2", "a1"], 0)
    );
    assert_eq!(desk.google.count("thread"), 1);
    // One that can't be read is counted.
    desk.google.say("thread", 200, json!({}));
    let found = search(|_| false).await;
    assert_eq!((found.mail.len(), found.missing), (0, 1));
    assert_eq!(found.partly, ["t1"]);
}

#[tokio::test]
async fn a_search_goes_on_until_enough_fits() {
    let desk = desk(vec![letter("a1", "sam@example.com", "Hi", "text")]).await;
    // Each page has ten long conversations.
    let page = |page: usize| {
        let thread = |i: usize| {
            let id = format!("p{page}x{i}");
            json!({"id": format!("t{id}"), "messageCount": 9, "messages": [{ "id": id }]})
        };
        let threads: Vec<_> = (0..10).map(thread).collect();
        json!({"threads": threads, "nextPageToken": format!("after{page}")})
    };
    desk.google.say("thread", 200, json!({}));
    let search = |fits: fn(&Mail) -> bool| {
        desk.google.pages(&[page(1), page(2), page(3), page(4)]);
        let gmail = desk.gmail.clone();
        async move { gmail.search("\"text\"", View::Some, &fits).await.unwrap() }
    };
    let found = search(|mail| mail.id == "p2x4").await;
    assert_eq!((ids(&found.mail), found.more), (vec!["p2x4"], true));
    assert_eq!(desk.google.count("list"), MAX_PAGES);
    assert_eq!(desk.google.last("list")["pageToken"], "after2");
    // Those that couldn't be completed on the first page.
    assert_eq!(found.missing, MAX_RESULTS);
    let before = desk.google.count("thread");
    let found = search(|_| false).await;
    assert_eq!(desk.google.count("list"), 2 * MAX_PAGES);
    assert!(found.mail.is_empty() && found.more);
    // Only so many are completed, on all pages together.
    assert_eq!(desk.google.count("thread") - before, MAX_RESULTS);
    assert_eq!(found.partly.len(), 3 * MAX_RESULTS);
    // The first page has one, and the second one the other nine.
    let before = desk.google.count("list");
    let found = search(|mail| mail.id == "p1x3" || mail.id.starts_with("p2") && mail.id != "p2x5");
    let found = found.await;
    let nine = [
        "p2x0", "p2x1", "p2x2", "p2x3", "p2x4", "p2x6", "p2x7", "p2x8", "p2x9",
    ];
    assert_eq!(ids(&found.mail)[1..], nine);
    assert_eq!((found.mail[0].id.as_str(), found.more), ("p1x3", true));
    assert_eq!(desk.google.count("list") - before, 2);
}

/// A page with a conversation for each of these emails.
fn page(mails: &[&str], next: &str) -> Value {
    let threads: Vec<_> = mails
        .iter()
        .map(|id| json!({"id": format!("t{id}"), "messages": [{ "id": id }]}))
        .collect();
    json!({"threads": threads, "nextPageToken": next, "omittedContent":
        {"omittedReasonCounts": [{"omittedCount": 1}]}})
}

#[tokio::test]
async fn what_an_earlier_page_had_does_not_come_again() {
    let desk = desk(vec![]).await;
    let mut last = page(&["a2", "a3", "a1", "a4"], "");
    let threads = last["threads"].as_array_mut().unwrap();
    // The same email in what claims to be another conversation, and one that
    // can't be read.
    threads.push(json!({"id": "tx", "messages": [{"id": "a1"}, {"id": "a5"}]}));
    threads.push(json!({"id": "ty"}));
    desk.google.pages(&[page(&["a1", "a2"], "next"), last]);
    let found = search(&desk).await.unwrap();
    assert_eq!(ids(&found.mail), ["a1", "a2", "a3", "a4", "a5"]);
    assert_eq!((found.withheld, found.missing, found.more), (2, 1, false));
}

#[tokio::test]
async fn what_was_found_stays_if_the_next_page_fails() {
    let desk = desk(vec![]).await;
    for (status, body) in [
        (503, json!({})),
        (200, given(&json!({"what": "else"}))),
        (400, json!({})),
    ] {
        desk.google.pages(&[page(&["a1"], "next")]);
        desk.google.say("list", status, body);
        let found = search(&desk).await.unwrap();
        assert_eq!((ids(&found.mail), found.more), (vec!["a1"], true));
        // Without anything found, the trouble is told.
        desk.google.pages(&[page(&[], "next")]);
        assert!(search(&desk).await.is_err());
    }
    // One that never comes doesn't use up the time for reading.
    desk.google.pages(&[page(&["a1"], "next")]);
    desk.google.stream(": wait\n");
    let search = tokio::time::timeout(Duration::from_secs(15), search(&desk));
    let found = search.await.expect("it waited").unwrap();
    assert_eq!((ids(&found.mail), found.more), (vec!["a1"], true));
}
