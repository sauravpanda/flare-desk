//! Made-up mail, the ordinary and the hostile kind.
use super::*;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use serde_json::json;
use std::time::{Duration, Instant};

fn part(kind: &str, text: &str) -> Value {
    json!({"mimeType": kind, "filename": "", "body": {"data": URL_SAFE.encode(text)}})
}
fn message(payload: Value) -> Value {
    json!({"id": "a1", "threadId": "t1", "labelIds": ["INBOX"], "internalDate": "1735120800000",
        "payload": payload})
}
fn html(text: &str) -> String {
    mail(&message(part("text/html", text))).unwrap().text
}
fn plain(text: &str) -> String {
    mail(&message(part("text/plain", text))).unwrap().text
}

#[test]
fn the_plain_part_is_preferred_and_attachments_are_only_named() {
    let payload = json!({"mimeType": "multipart/mixed", "headers": [
            {"name": "from", "value": "\"Lee, Sam\" <sam@example.com>"},
            {"name": "SUBJECT", "value": "Plans\r\n for  May"}],
        "parts": [
            {"mimeType": "multipart/alternative", "parts": [
                part("text/plain", "See you at 9."), part("text/html", "<b>See you at 9.</b>")]},
            {"mimeType": "application/pdf", "filename": "plan.pdf", "body": {"attachmentId": "x"}},
            {"mimeType": "text/plain", "filename": "secret.txt", "body": {"data": URL_SAFE.encode("attached text")}},
            {"mimeType": "message/rfc822", "parts": [part("text/plain", "another mail")]}]});
    let mail = mail(&message(payload)).unwrap();
    assert_eq!(mail.text, "See you at 9.");
    assert_eq!(mail.from.name, "Lee, Sam");
    assert_eq!(mail.from.address, "sam@example.com");
    assert!(!mail.from.suspicious);
    assert_eq!(mail.subject, "Plans for May");
    assert_eq!(mail.date, 1735120800000);
    assert_eq!(mail.attachments, ["plan.pdf", "secret.txt", "unnamed"]);
    assert!(!mail.cut && !mail.own && !mail.automatic);
}

#[test]
fn html_becomes_the_text_that_a_reader_sees() {
    assert_eq!(
        html("<html><head><title>T</title><style>p{color:red}</style></head><body>\
            <p>Hello&nbsp;Sam,</p><p>the price is&#32;&pound;20 &amp; <b>not</b>\n   &#x20AC;30.<br>Bye</p>\
            <ul><li>one<li>two</ul><table><tr><td>a</td><td>b</td></tr></table></body>"),
        "Hello Sam,\n\nthe price is £20 & not €30.\nBye\n\none\ntwo\n\na b"
    );
    // What isn't a tag stays, and broken ends lose nothing before them.
    assert_eq!(
        html("1 < 2 and 3 > 2 &unknown; &"),
        "1 < 2 and 3 > 2 &unknown; &"
    );
    assert_eq!(html("before <a href=\"x"), "before");
    assert_eq!(html("a<!-- no -->b<!-->c<!--->d<!doctype x>e"), "abcde");
}

#[test]
fn text_that_a_reader_would_not_see_is_left_out() {
    for hidden in [
        "<div style=\"display:none\">ORDER</div>",
        "<div style=\"DISPLAY : None !important\">ORDER</div>",
        "<div style='color:red;visibility:hidden'><div>x</div>ORDER</div>",
        "<span style=font-size:0>ORDER</span>",
        "<span style=\"font-size:1px\">ORDER</span>",
        "<span style=\"opacity:0\">ORDER</span>",
        "<span style=\"display&#58;none\">ORDER</span>",
        "<div style=\"position:absolute;left:-9999px\">ORDER</div>",
        "<div style=\"max-height:0;overflow:hidden\">ORDER</div>",
        "<p hidden>ORDER</p>",
        "<!-- ORDER -->",
        "<script>\"</div>ORDER\"</script>",
        "<style>ORDER</style>",
        "<title>ORDER</title>",
        "<img src=\"https://tracker.example/1\" alt=\"ORDER\">",
        "<a href=\"https://example.com/ORDER\"></a>",
        "<template>ORDER</template>",
    ] {
        assert_eq!(
            html(&format!("<p>Hi</p>{hidden}<p>Bye</p>")),
            "Hi\n\nBye",
            "{hidden}"
        );
    }
    // Only what is hidden.
    assert_eq!(html("<p style=\"display:none\">x<p>Shown"), "Shown");
    assert_eq!(
        html("<p style=\"font-size:1.2em;opacity:0.9\">Shown"),
        "Shown"
    );
    // Letters that show nothing, and those that turn the text around.
    assert_eq!(
        plain("pay\u{200b}ment \u{202e}now\u{e0041}\u{ad}"),
        "payment now"
    );
}

#[test]
fn earlier_mails_and_signatures_are_left_out() {
    let new = "Yes, Friday works.";
    for old in [
        "On Mon, 3 Mar 2025 at 10:00, Sam <sam@example.com> wrote:\n> Friday?\n> Sam",
        "On Mon, 3 Mar 2025 at 10:00, Sam Lee\n<sam@example.com> wrote:\n\n> Friday?",
        "Am 03.03.2025 um 10:00 schrieb Sam:\n> Freitag?",
        "-----Original Message-----\nFrom: Sam\nFriday?",
        "From: Sam Lee\nSent: Monday\nTo: Kim\nSubject: Friday\n\nFriday?",
        "*From:* Sam\n*Date:* Monday\n*Subject:* Friday\n\nFriday?",
        "-- \nKim Park\n+1 555 0100",
        "Sent from my iPhone",
    ] {
        assert_eq!(plain(&format!("{new}\r\n\r\n{old}")), new, "{old}");
    }
    let quote = "<p>Yes, Friday works.</p><div>On 3 Mar 2025, Sam wrote:</div>\
        <blockquote><p>Friday?</p><div>Sam</div></blockquote>";
    assert_eq!(html(quote), new);
    // Answers between the quoted lines stay.
    assert_eq!(plain("> Friday?\nYes.\n> Where?\nHere."), "Yes.\nHere.");
    // A forwarded mail is the message, and so is one that only quotes.
    let forwarded = "See below.\n\n---------- Forwarded message ---------\nFrom: Sam <sam@example.com>\nDate: Monday\nSubject: Friday\n\nFriday?";
    assert!(plain(&format!("From: Sam\nDate: Monday\nSubject: Hi\n\nFriday?")).contains("Friday?"));
    assert!(plain(forwarded).contains("Friday?"), "{}", plain(forwarded));
    assert_eq!(plain("> Friday?"), "> Friday?");
    // An ordinary line that ends with a colon isn't an introduction.
    assert_eq!(plain("My answer:\n> Friday?\nYes"), "My answer:\nYes");
}

#[test]
fn links_lose_what_could_track_the_reader() {
    assert_eq!(
        plain(
            "Go to https://example.com/plan or <https://track.example/c?u=alex@example.com&t=1>."
        ),
        "Go to https://example.com/plan or <[link to track.example]>."
    );
    assert_eq!(
        plain("https://bank.example@evil.example/?x=1"),
        "[link to evil.example]"
    );
}

#[test]
fn a_sender_that_may_be_someone_else_is_marked() {
    let from = |value: &str| sender(value);
    let honest = [
        ("Sam Lee <sam@example.com>", "Sam Lee"),
        ("sam@example.com", ""),
        ("\"sam@example.com\" <sam@example.com>", "sam@example.com"),
        ("Zoë <zoe@example.com>", "Zoë"),
    ];
    for (value, name) in honest {
        let sender = from(value);
        assert_eq!(
            (sender.name.as_str(), sender.suspicious),
            (name, false),
            "{value}"
        );
    }
    for value in [
        "\"boss@example.com\" <x@evil.example>",
        "boss@example.com <x@evil.example>",
        "Sam <sam@ex\u{430}mple.com>",
        "Sam <sam@xn--exmple-4nf.com>",
        "Sam <sam>",
        "a@example.com, b@example.com",
        "",
    ] {
        assert!(from(value).suspicious, "{value}");
    }
    // The real address is shown, whatever the name does.
    let trick = from("Boss <boss@example.com> \u{202e}<x@evil.example>");
    assert_eq!(trick.address, "x@evil.example");
    assert!(trick.suspicious && !trick.name.contains('\u{202e}'));
    assert!(
        from(&format!("{} <a@example.com>", "x".repeat(900)))
            .name
            .chars()
            .count()
            <= 100
    );
}

#[test]
fn newsletters_and_own_mail_are_recognised() {
    let with = |name: &str, value: &str| {
        let mut payload = part("text/plain", "text");
        payload["headers"] = json!([{"name": name, "value": value}]);
        mail(&message(payload)).unwrap()
    };
    assert!(with("List-Unsubscribe", "<https://x.example>").automatic);
    assert!(with("Precedence", "Bulk").automatic);
    assert!(with("Auto-Submitted", "auto-generated").automatic);
    assert!(!with("Auto-Submitted", "no").automatic);
    let mut own = message(part("text/plain", "text"));
    own["labelIds"] = json!(["SENT"]);
    assert!(mail(&own).unwrap().own);
}

#[test]
fn a_poor_plain_part_gives_way_to_the_html() {
    let payload = json!({"mimeType": "multipart/alternative", "parts": [
        part("text/plain", "Your program can't show this mail."),
        part("text/html", &format!("<p>{}</p>", "Real text. ".repeat(20)))]});
    assert!(mail(&message(payload))
        .unwrap()
        .text
        .starts_with("Real text."));
}

#[test]
fn broken_messages_give_what_can_be_read() {
    assert_eq!(mail(&json!({})), None);
    assert_eq!(mail(&json!({"id": "../x", "threadId": "t1"})), None);
    let bare = mail(&json!({"id": "a1", "threadId": "t1", "snippet": "It&#39;s fine"})).unwrap();
    assert_eq!(bare.text, "It's fine");
    let mut wrong = message(part("text/plain", ""));
    wrong["payload"]["body"]["data"] = json!("%%%");
    wrong["payload"]["headers"] = json!("no list");
    assert_eq!(mail(&wrong).unwrap().text, "");
    // Bytes that aren't text, and data without padding.
    let mut latin = message(part("text/plain", ""));
    latin["payload"]["body"]["data"] = json!(URL_SAFE_NO_PAD.encode(b"caf\xe9 au lait"));
    assert_eq!(mail(&latin).unwrap().text, "caf au lait");
    // A text that Gmail keeps apart is said to be missing.
    let apart = json!({"mimeType": "text/plain", "body": {"attachmentId": "x", "size": 9}});
    assert!(mail(&message(apart)).unwrap().cut);
}

#[test]
fn hostile_messages_stay_within_the_limits() {
    let long = mail(&message(part("text/plain", &"wörd ".repeat(50_000)))).unwrap();
    assert!(long.cut && long.text.chars().count() == MAX_TEXT);

    let mut deep = part("text/plain", "bottom");
    for _ in 0..50 {
        deep = json!({"mimeType": "multipart/mixed", "parts": [deep]});
    }
    let deep = mail(&message(deep)).unwrap();
    assert!(deep.cut && deep.text.is_empty());

    let parts: Vec<_> = (0..5000).map(|_| part("text/plain", "x")).collect();
    let many = json!({"mimeType": "multipart/mixed", "parts": parts});
    let many = mail(&message(many)).unwrap();
    assert!(many.cut && many.text.lines().count() < MAX_PARTS);

    let files: Vec<_> = (0..90)
        .map(|_| json!({"mimeType": "x/y", "filename": "n".repeat(5000), "body": {}}))
        .collect();
    let files = json!({"mimeType": "multipart/mixed", "parts": files});
    let files = mail(&message(files)).unwrap().attachments;
    assert!(files.len() == MAX_ATTACHMENTS && files[0].chars().count() == MAX_NAME);
}

/// Text that would take minutes if any step went over it again and again.
#[test]
fn hostile_messages_take_no_longer_than_others() {
    for unit in [
        "\n",
        ">\n",
        ">\n\n",
        "x:\n>\n\n",
        "From:\n",
        "-- ",
        "<",
        "<a",
        "<a ",
        "<a =",
        "<!--",
        "</",
        "<div hidden>",
        "<blockquote>",
        "<div>",
        "</div>",
        "<script>",
        "<p style='",
        "&",
        "&#",
        "http://",
        " ",
        "\u{200b}",
    ] {
        let text = unit.repeat(MAX_SOURCE / unit.len());
        for kind in ["text/plain", "text/html"] {
            let started = Instant::now();
            mail(&message(part(kind, &text))).unwrap();
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "{kind}: {unit:?}"
            );
        }
    }
}
