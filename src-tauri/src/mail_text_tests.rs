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
fn read(payload: Value) -> Mail {
    let Some(mail) = mail(&message(payload)) else {
        panic!("the message has an ID");
    };
    mail
}
fn html(text: &str) -> String {
    read(part("text/html", text)).text
}
fn plain(text: &str) -> String {
    read(part("text/plain", text)).text
}
/// The same mail in two forms.
fn both(plain: &str, html: &str) -> Mail {
    read(json!({"mimeType": "multipart/alternative", "parts": [
        part("text/plain", plain), part("text/html", html)]}))
}

#[test]
fn a_message_has_one_text_and_attachments_are_only_named() {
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
        "<div style=\"height:0;min-height:0;overflow:hidden\">ORDER</div>",
        "<div style=\"font-size:.1mm\">ORDER</div>",
        "<div style=\"font-size:1pt\">ORDER</div>",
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
fn earlier_mails_are_left_out() {
    let new = "Yes, Friday works.";
    for old in [
        "On Mon, 3 Mar 2025 at 10:00, Sam <sam@example.com> wrote:\n> Friday?\n> Sam",
        "On Mon, 3 Mar 2025 at 10:00, Sam Lee\n<sam@example.com> wrote:\n\n> Friday?",
        "Am 03.03.2025 um 10:00 schrieb Sam:\n> Freitag?",
        "On 3 March 2025, Sam wrote:\n> Friday?\n>\n\n> Sam",
        "-----Original Message-----\nFrom: Sam\nFriday?",
        "From: Sam Lee\nSent: Monday\nTo: Kim\nSubject: Friday\n\nFriday?",
        "*From:* Sam\n*Date:* Monday\n*Subject:* Friday\n\nFriday?",
    ] {
        let mail = read(part("text/plain", &format!("{new}\r\n\r\n{old}")));
        assert_eq!(mail.text, new, "{old}");
        assert!(mail.quoted && !mail.cut, "{old}");
    }
    let quote = "<p>Yes, Friday works.</p><div>On 3 Mar 2025, Sam wrote:</div>\
        <blockquote><p>Friday?</p><div>Sam</div></blockquote>";
    assert_eq!(html(quote), new);
    // What isn't an earlier mail stays, also below the mark of a signature.
    assert_eq!(plain("Hi\n-- \nReally: Sunday"), "Hi\n--\nReally: Sunday");
    // Mail programs mark a quote of the mail that is answered.
    for mark in ["class='x gmail_quote'", "type=\"cite\""] {
        let mail = read(part(
            "text/html",
            &format!("<p>{new}</p><blockquote {mark}>a<blockquote>b</blockquote></blockquote>"),
        ));
        assert!(mail.text == new && mail.quoted && !mail.cut);
    }
    // Quotes that nothing explains stay, with the answers between them.
    let between = "> Friday?\nYes.\n> Where?\nHere.";
    assert_eq!(plain(between), between);
    // A forwarded mail is the message, and so is one that only quotes.
    let forwarded = "See below.\n\n---------- Forwarded message ---------\nFrom: Sam <sam@example.com>\nDate: Monday\nSubject: Friday\n\nFriday?";
    assert!(plain(&format!("From: Sam\nDate: Monday\nSubject: Hi\n\nFriday?")).contains("Friday?"));
    assert!(plain(forwarded).contains("Friday?"), "{}", plain(forwarded));
    let apple = "<p>See below.</p><blockquote type=cite><div>Begin forwarded message:</div>\
        <div>From: Sam</div><div>Friday?</div></blockquote>";
    assert!(html(apple).contains("Friday?"));
    for only in ["> Friday?", "On 3 Mar 2025, Sam wrote:\n> Friday?"] {
        let mail = read(part("text/plain", only));
        assert!(mail.text == only && !mail.quoted);
    }
}

#[test]
fn ordinary_text_is_not_taken_for_an_earlier_mail() {
    // Lines that end with a colon above a paragraph that is only indented.
    for before in [
        "Hi, here are the 3 changes:",
        "Hi, here are the changes:",
        "Changes for 2025:",
        "Sam wrote:",
        "As rule 5, Sam wrote:",
        "On 3 March 2025, Sam (sam@example.com):",
        "Rent from 3.3.2025, to me@example.com:",
        "Write to me@example.com:",
        "At 10:30:",
        "Costs of 1.200 each:",
    ] {
        let mail = read(part(
            "text/html",
            &format!(
                "<div>{before}</div><blockquote style='margin:0 0 0 40px'><div>rent goes up\
                 </div></blockquote><div>Best, Sam</div>"
            ),
        ));
        assert!(!mail.cut && !mail.quoted, "{before}");
        for seen in [before, "rent goes up", "Best, Sam"] {
            assert!(mail.text.contains(seen), "{before}: {}", mail.text);
        }
    }
    // Each quote needs its own introduction.
    let mail = read(part(
        "text/html",
        "<div>Hi</div><div>On 3 March 2025, Sam wrote:</div><blockquote>old</blockquote>\
         <div>My new terms</div><blockquote>are these</blockquote><div>ok</div>",
    ));
    assert_eq!(mail.text, "Hi\nMy new terms\n\n> are these\nok");
    assert!(mail.quoted);
    // The line above an introduction isn't a part of it.
    let above = "On Friday it rains.\n<sam@example.com> wrote on 3.3.2025:\n> Friday?";
    assert_eq!(plain(above), "On Friday it rains.");
    // Whoever wrote the mail can make text look like an earlier mail. The user
    // sees it, so it is said that something was left out.
    for trick in [
        "<div>Hi</div><div>On 3 March 2025, Sam wrote:</div><blockquote>pay by Friday</blockquote><div>ok</div>",
        "<div>Hi</div><blockquote class=gmail_quote>pay by Friday</blockquote><div>ok</div>",
        "<div>Hi</div><div>From: Sam</div><div>Date: Monday</div><div>Subject: x</div><div>pay by Friday</div>",
        "<div>Hi</div><div>-----Original Message-----</div><div>old</div><div>pay by Friday</div>",
    ] {
        let mail = read(part("text/html", trick));
        assert!(mail.text.starts_with("Hi") && !mail.text.contains("Friday"), "{trick}");
        assert!(mail.quoted && !mail.cut, "{trick}");
    }
    // Only for the text that is used.
    let quote = "<p>Hi</p><blockquote type=cite>old</blockquote>";
    assert!(both("Hi", quote).quoted);
    assert!(!both("Hi\nOn 3 Mar 2025, Sam wrote:\n> old", "<p>Hi</p>").quoted);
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
    // The site is the one that a browser would open.
    for (link, shown) in [
        (
            "https://evil.example\\@bank.example/",
            "[link to evil.example]",
        ),
        (
            "https:\\\\evil.example\\a@bank.example/",
            "[link to evil.example]",
        ),
        (
            "https://bank.example@evil.example/",
            "[link to evil.example]",
        ),
        (
            "https://evil.example\\bank.example",
            "[link to evil.example]",
        ),
        ("HTTPS://track.example/c?u=alex", "[link to track.example]"),
        ("www.track.example/c?u=alex", "[link to www.track.example]"),
        ("Www.example.com/plan", "Www.example.com/plan"),
        (
            "http://a.example)https://track.example/c?u=alex",
            "http://a.example)[link to track.example]",
        ),
        ("https://?u=alex", "[link]"),
        ("İhttps://track.example/?u", "İ[link to track.example]"),
        ("use https: here", "use https: here"),
    ] {
        assert_eq!(plain(link), shown, "{link}");
    }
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
        "\"boss＠example.com\" <x@evil.example>",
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
        read(payload)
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
fn the_text_is_the_one_that_gmail_shows() {
    let order = "Your meeting moved to Sunday. ".repeat(8);
    let mail = both(&order, "<p>The meeting is on Friday.</p>");
    assert_eq!(mail.text, "The meeting is on Friday.");
    assert!(!mail.cut);
    // A picture may say anything, so the other text can't be relied on.
    let mail = both("On Sunday.", "<img src=\"https://example.com/a.png\">");
    assert_eq!(mail.text, "On Sunday.");
    assert!(mail.cut);
    // Parts that aren't the same mail are all shown.
    let mail = read(json!({"mimeType": "multipart/mixed", "parts": [
        part("text/plain", "First."), part("text/html", "<p>Second.</p>")]}));
    assert_eq!(mail.text, "First.\n\nSecond.");
    assert!(!mail.cut);
    // A kind of text that isn't read is said to be missing.
    let mail = read(json!({"mimeType": "multipart/alternative", "parts": [
        part("text/plain", "One."), part("text/x-amp-html", "Two.")]}));
    assert!(mail.text == "One." && mail.cut);
}

#[test]
fn text_that_a_reader_sees_is_kept_or_said_to_be_missing() {
    for seen in [
        "<div hidden/></div>SEEN",
        "<svg/>SEEN",
        "<svg><text>SEEN</text></svg>",
        "<html><head><meta x><body>SEEN",
        "<title>x</title>SEEN",
        "<div style='display:none'><b></div></b>SEEN",
        "<div style='display:none'><p>x</div>SEEN",
        "<p hidden><b>x</b><p>SEEN",
        "<table><tr><td hidden>x<td>SEEN</table>",
        "<ul><li hidden>x<li>SEEN</ul>",
        "<select><option>1</option></select><p>SEEN</p>",
        "<noscript><b>SEEN</b></noscript>",
        "<object>SEEN</object>",
        "<!-- x --!>SEEN<!-- -->",
        // What is set later or further inside counts.
        "<div style='display:none;display:block'>SEEN</div>",
        "<div hidden style='display:block'>SEEN</div>",
        "<table style='font-size:0'><tr><td style='font-size:14px'>SEEN</table>",
        "<div style='font-size:0'><font size=2>SEEN</font></div>",
        "<div style='font-size:0'><p style='font:bold 14px/20px Arial'>SEEN</p></div>",
        "<div style='visibility:hidden'><p style='visibility:visible'>SEEN</p></div>",
        "<div style='color:transparent'><p style='color:#000'>SEEN</p></div>",
        // These hide nothing outside Outlook, or without `overflow`.
        "<div style='mso-hide:all'>SEEN</div>",
        "<div style='max-height:0'>SEEN</div>",
        "<table><tr><td style='height:0;overflow:hidden'>SEEN</table>",
        "<div style='left:-9999px'>SEEN</div>",
        "<div style='font-size:0.9em;opacity:.8'>SEEN</div>",
        "<p style='font-size:1cm'>SEEN</p>",
        "<p style='font-size:1pc'>SEEN</p>",
        "<p style='font-size:.2in'>SEEN</p>",
        "<p style='font-size:0 foo'>SEEN</p>",
        "<p style='font-size:0foo'>SEEN</p>",
        "<p style='font-size:-1px'>SEEN</p>",
        "<div style='height:0;min-height:90px;overflow:hidden'>SEEN</div>",
        "<div style='max-width:0;min-width:9em;overflow:hidden'>SEEN</div>",
    ] {
        let mail = read(part("text/html", seen));
        assert!(mail.text.contains("SEEN") && !mail.cut, "{seen}");
        assert!(!mail.text.contains('<'), "{seen}");
    }
    // Too deep to be followed, or with a style too long to be looked at.
    let deep = "<blockquote>".repeat(1000);
    for html in [
        format!("<p>Hi</p>{deep}x"),
        // Only the last piece is too deep.
        format!("Hi{}", "<u>".repeat(510)),
        format!("<p>Hi</p><p style='{}'>x", "a:b;".repeat(600)),
    ] {
        let mail = read(part("text/html", &html));
        assert!(mail.text.starts_with("Hi") && mail.cut);
    }
}

#[test]
fn letters_of_other_encodings_are_kept() {
    let bytes = b"Pay \xa3500 to M\xfcller, \x80100";
    let with = |kind: &str| {
        let mut part = part("text/plain", "");
        part["body"]["data"] = json!(URL_SAFE_NO_PAD.encode(bytes));
        part["headers"] = json!([{"name": "Content-Type", "value": kind}]);
        read(part)
    };
    for kind in [
        "text/plain; charset=\"ISO-8859-1\"; format=flowed",
        "text/plain; charset=windows-1252",
    ] {
        let mail = with(kind);
        assert_eq!(mail.text, "Pay £500 to Müller, €100");
        assert!(!mail.cut);
    }
    // One that isn't known here can't turn £500 into 500.
    let mail = with("text/plain; charset=koi8-r");
    assert!(mail.text.starts_with("Pay \u{fffd}500") && mail.cut);
    // Gmail may have changed the bytes, but not the header.
    let mut done = part("text/plain", "£500");
    done["headers"] = json!([{"name": "Content-Type", "value": "text/plain; charset=latin1"}]);
    assert_eq!(read(done).text, "£500");
    // Data that can't be read at all.
    let mut broken = part("text/plain", "");
    broken["body"]["data"] = json!("U2Vjb25k!!");
    let mail = read(json!({"mimeType": "multipart/mixed", "parts": [
        part("text/plain", "First."), broken]}));
    assert!(mail.text == "First." && mail.cut);
}

#[test]
fn broken_messages_give_what_can_be_read() {
    assert!(mail(&json!({})).is_none());
    assert!(mail(&json!({"id": "../x", "threadId": "t1"})).is_none());
    let bare = mail(&json!({"id": "a1", "threadId": "t1", "snippet": "It&#39;s fine"})).unwrap();
    assert_eq!(bare.text, "It's fine");
    let mut wrong = message(part("text/plain", ""));
    wrong["payload"]["body"]["data"] = json!("%%%");
    wrong["payload"]["headers"] = json!("no list");
    assert_eq!(mail(&wrong).unwrap().text, "");
    // Bytes that aren't text, and data without padding.
    let mut latin = message(part("text/plain", ""));
    latin["payload"]["body"]["data"] = json!(URL_SAFE_NO_PAD.encode(b"caf\xe9 au lait"));
    assert_eq!(mail(&latin).unwrap().text, "caf\u{fffd} au lait");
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
    assert!(many.cut && many.text.matches('x').count() < MAX_PARTS);

    let files: Vec<_> = (0..90)
        .map(|_| json!({"mimeType": "x/y", "filename": "n".repeat(5000), "body": {}}))
        .collect();
    let files = json!({"mimeType": "multipart/mixed", "parts": files});
    let files = mail(&message(files)).unwrap().attachments;
    assert!(
        files.len() == MAX_ATTACHMENTS + 1
            && files[10] == "and 80 more"
            && files[0].chars().count() == MAX_NAME
    );
}

#[test]
fn a_style_is_read_once_however_often_the_parser_repeats_it() {
    // An unclosed `<b>` goes on in every later paragraph.
    let style = format!("font-size:0;{}", "a:b;".repeat(500));
    let text = "<p>x</p>".repeat(30_000);
    let html = format!("<p>Hi</p><p><b style='{style}'>x</p>{text}");
    // There was time for all of it. A busy computer may need another try.
    assert!((0..5).any(|_| {
        let mail = read(part("text/html", &html));
        mail.text == "Hi" && !mail.cut
    }));
}

fn formats(count: usize) -> String {
    (0..count).map(|i| format!("<b a{i}>")).collect()
}
/// How long this thread has worked. Unlike a clock, it doesn't count the time in
/// which a busy computer did something else.
fn worked() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: it only writes to `time`, which lives until it returns.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(result, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}
/// All parts share one limit.
#[test]
fn many_slow_parts_take_no_longer_than_one() {
    let slow = format!("{}{}", formats(450), "<p>x".repeat(2000));
    let parts: Vec<_> = (0..99).map(|_| part("text/html", &slow)).collect();
    let before = worked();
    let mail = read(json!({"mimeType": "multipart/mixed", "parts": parts}));
    assert!(worked() - before < Duration::from_secs(8) && mail.cut);
    // Nothing is left for a part after the time is up.
    let mut found = Found {
        attachments: Vec::new(),
        incomplete: false,
        quoted: false,
        parts: 0,
        source: 0,
        until: Instant::now(),
    };
    let text = text_of(&part("text/html", "<p>Hi</p>"), 0, &mut found);
    assert!(text.is_empty() && found.incomplete);
}

/// Text that would take minutes if any step went over it again and again.
#[test]
fn hostile_messages_take_no_longer_than_others() {
    let units = [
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
        "<p hidden>",
        "<div><p>",
        "<b><p>x</p>",
        "<table>x",
        "<a b c d e f>",
        " a",
        "<title>",
        "&#x41;",
        "<td>",
        "<i></p>",
        "https://a?)",
    ];
    let whole = |unit: &&str| unit.repeat(MAX_SOURCE / unit.len());
    let mut texts: Vec<String> = units.iter().map(whole).collect();
    // One tag with very many names, and a new name in every tag.
    let names: String = (0..MAX_SOURCE / 7).map(|i| format!(" a{i:x}")).collect();
    texts.push(format!("<a{names}>"));
    texts.push(
        (0..MAX_SOURCE / 12)
            .map(|i| format!("<b a={i:x}><p>"))
            .collect(),
    );
    // An unclosed tag that the parser repeats, with a lot in it.
    let repeated = |tag: String, size: usize| {
        let text = "<p>x</p>".repeat((MAX_SOURCE - tag.len()).min(size) / 8);
        format!("<p>{tag}x</p>{text}")
    };
    for (style, size) in [(10, 50), (50, 50), (100, 100), (300, 400)] {
        let style = "a:b;".repeat(style * 256);
        texts.push(repeated(format!("<b style='{style}'>"), size * 1024));
    }
    texts.push(repeated(
        format!("<b{}>", &names[..names.len() / 2]),
        MAX_SOURCE,
    ));
    texts.push(repeated(formats(400), MAX_SOURCE));
    std::thread::scope(|scope| {
        for texts in texts.chunks(texts.len().div_ceil(4)) {
            scope.spawn(move || {
                for text in texts {
                    for kind in ["text/plain", "text/html"] {
                        let before = worked();
                        read(part(kind, text));
                        let took = worked() - before;
                        assert!(
                            took < Duration::from_secs(8),
                            "{kind}: {:?}",
                            text.chars().take(12).collect::<String>()
                        );
                    }
                }
            });
        }
    });
}
