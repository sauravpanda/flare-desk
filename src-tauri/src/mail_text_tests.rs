//! Made-up mail, the ordinary and the hostile kind.
use super::*;
use serde_json::json;
use std::time::{Duration, Instant};

fn message(kind: &str, text: &str) -> Value {
    json!({"id": "a1", "labelIds": ["INBOX"], "internalDate": "1735120800000", kind: text})
}
fn full(message: &Value) -> Mail {
    let Some(mail) = mail(message, "t1", true) else {
        panic!("the message has an ID");
    };
    mail
}
fn read(kind: &str, text: &str) -> Mail {
    full(&message(kind, text))
}
const PLAIN: &str = "plaintextBody";
const HTML: &str = "htmlBody";
fn html(text: &str) -> String {
    read(HTML, text).text
}
fn plain(text: &str) -> String {
    read(PLAIN, text).text
}
/// The same mail in two forms.
fn both(plain: &str, html: &str) -> Mail {
    let mut message = message(HTML, html);
    message[PLAIN] = json!(plain);
    full(&message)
}

#[test]
fn a_message_has_one_text_and_attachments_are_only_named() {
    let mut message = message(HTML, "<b>See you at 9.</b>");
    message[PLAIN] = json!("See you at 9.");
    message["sender"] = json!("sam@example.com");
    message["addressDisplayNames"] = json!([
        {"emailAddress": "kim@example.com", "displayName": "Kim"},
        {"emailAddress": "Sam@example.com", "displayName": "Lee, Sam"}]);
    message["subject"] = json!("Plans\r\n for  May");
    message["attachments"] = json!([
        {"id": "x", "mimeType": "application/pdf", "filename": "plan.pdf"},
        {"id": "y", "mimeType": "text/plain", "filename": "secret.txt"},
        {"id": "z", "mimeType": "message/rfc822"}]);
    let mail = full(&message);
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
        let mail = read(PLAIN, &format!("{new}\r\n\r\n{old}"));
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
        let mail = read(
            HTML,
            &format!("<p>{new}</p><blockquote {mark}>a<blockquote>b</blockquote></blockquote>"),
        );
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
        let mail = read(PLAIN, only);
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
        let mail = read(
            HTML,
            &format!(
                "<div>{before}</div><blockquote style='margin:0 0 0 40px'><div>rent goes up\
                 </div></blockquote><div>Best, Sam</div>"
            ),
        );
        assert!(!mail.cut && !mail.quoted, "{before}");
        for seen in [before, "rent goes up", "Best, Sam"] {
            assert!(mail.text.contains(seen), "{before}: {}", mail.text);
        }
    }
    // Each quote needs its own introduction.
    let mail = read(
        HTML,
        "<div>Hi</div><div>On 3 March 2025, Sam wrote:</div><blockquote>old</blockquote>\
         <div>My new terms</div><blockquote>are these</blockquote><div>ok</div>",
    );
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
        let mail = read(HTML, trick);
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
fn a_name_belongs_to_the_senders_address() {
    let from = |sender: &str, names: Value| {
        full(&json!({"id": "a1", "sender": sender, "addressDisplayNames": names})).from
    };
    let named = |address: &str, name: &str| json!({"emailAddress": address, "displayName": name});
    // The sender has none, and another one isn't taken for it.
    let bare = from("x@evil.example", json!([named("boss@example.com", "Boss")]));
    assert!(bare.name.is_empty() && !bare.suspicious);
    for names in [
        json!([named("x@evil.example", "boss@example.com")]),
        json!([
            named("x@evil.example", "Boss"),
            named("x@evil.example", "X")
        ]),
    ] {
        let from = from("x@evil.example", names);
        assert!(from.suspicious && from.address == "x@evil.example");
    }
    let odd = json!([named("x@evil.example", "\u{202e}Boss <boss@example.com>")]);
    let odd = from("x@evil.example", odd);
    assert!(odd.suspicious && !odd.name.contains('\u{202e}'));
    // The whole header instead of the address.
    let whole = from("Sam Lee <sam@example.com>", json!("no list"));
    assert_eq!(
        (&*whole.name, &*whole.address),
        ("Sam Lee", "sam@example.com")
    );
    assert!(from("", json!([])).suspicious);
}

#[test]
fn the_date_is_the_one_that_gmail_set_if_there_is_one() {
    let date = |fields: Value| {
        let mut message = fields;
        message["id"] = json!("a1");
        full(&message).date
    };
    let day = 1_772_323_200_000;
    assert_eq!(
        date(json!({"internalDate": "5", "date": "2026-03-01T00:00:00Z"})),
        5
    );
    assert_eq!(date(json!({"date": "2026-03-01T00:00:00Z"})), day);
    assert_eq!(
        date(json!({"date": "2026-03-01T01:02:03.5Z"})),
        day + 3_723_000
    );
    for wrong in [
        "",
        "yesterday",
        "2026-03-01",
        "2026-13-01T00:00:00Z",
        "2026-00-01T00:00:00Z",
        "2026-03-00T00:00:00Z",
        "1969-03-01T00:00:00Z",
        "99999-03-01T00:00:00Z",
        "2026-03-01T24:00:00Z",
        "2026-03-01T00:00:00+02:00",
        "-1-03-01T00:00:00Z",
        "2026-03-01T00:00:00:00Z",
        "2026-03T00:00Z",
    ] {
        assert_eq!(
            date(json!({"date": wrong, "internalDate": "x"})),
            0,
            "{wrong}"
        );
    }
}

#[test]
fn automatic_and_own_mail_are_recognised() {
    let with = |label: &str, sender: &str| {
        let mut message = message(PLAIN, "text");
        message["labelIds"] = json!(["INBOX", label]);
        message["sender"] = json!(sender);
        full(&message)
    };
    for group in ["PROMOTIONS", "SOCIAL", "UPDATES", "FORUMS"] {
        assert!(with(&format!("CATEGORY_{group}"), "sam@example.com").automatic);
    }
    for address in [
        "No-Reply@x.example",
        "do_not_reply@x.example",
        "mailer-daemon@x.example",
    ] {
        assert!(with("UNREAD", address).automatic, "{address}");
    }
    assert!(!with("CATEGORY_PERSONAL", "sam@noreply.example").automatic);
    assert!(with("SENT", "me@example.com").own);
    assert!(!with("UNREAD", "me@example.com").own);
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
        let mail = read(HTML, seen);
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
        let mail = read(HTML, &html);
        assert!(mail.text.starts_with("Hi") && mail.cut);
    }
}

#[test]
fn a_text_that_is_not_whole_is_said_to_be() {
    // Marks of letters that Google couldn't read, and of an encoding that
    // passes for plain text: £500 can't turn into 500 unseen.
    for text in ["Pay \u{fffd}500", "\u{1b}$B$3$s"] {
        assert!(read(PLAIN, text).cut && read(HTML, text).cut, "{text}");
    }
    assert!(!read(PLAIN, "Pay £500").cut);
    // Gmail has a preview, but gives no text.
    let mut preview = json!({"id": "a1", "snippet": "It&#39;s fine"});
    for text in [Value::Null, json!(""), json!(["no text"])] {
        preview[PLAIN] = text;
        let mail = full(&preview);
        assert!(mail.text == "It's fine" && mail.cut);
    }
    // Only the preview was asked for, whatever else is there.
    preview[PLAIN] = json!("the text");
    let listed = mail(&preview, "t1", false).unwrap();
    assert!(listed.text == "It's fine" && !listed.cut);
    // An email without any text.
    let empty = full(&json!({"id": "a1"}));
    // Its text was asked for, and there is none.
    assert!(empty.text.is_empty() && empty.cut);
    let shown = mail(&json!({"id": "a1"}), "t1", false).unwrap();
    assert!(!shown.cut);
}

#[test]
fn broken_messages_give_what_can_be_read() {
    for message in [
        json!({}),
        json!([]),
        json!({"id": "../x"}),
        json!({"id": 1}),
    ] {
        assert!(mail(&message, "t1", true).is_none());
    }
    assert!(mail(&json!({"id": "a1"}), "../x", true).is_none());
    let odd = full(
        &json!({"id": "a1", "sender": 1, "subject": {}, "labelIds": "SENT",
        "addressDisplayNames": [1, {}, {"emailAddress": 1}], "attachments": [1, {}],
        "internalDate": 5, "plaintextBody": "text", "unknown": {"deep": [1]}}),
    );
    assert!(odd.text == "text" && !odd.own && odd.date == 0);
    assert_eq!(odd.attachments, ["unnamed", "unnamed"]);
}

#[test]
fn hostile_messages_stay_within_the_limits() {
    let long = read(PLAIN, &"wörd ".repeat(50_000));
    assert!(long.cut && long.text.chars().count() == MAX_TEXT);

    let mut message = message(PLAIN, "x");
    message["attachments"] = json!(vec![json!({"filename": "n".repeat(5000)}); 90]);
    message["subject"] = json!("s".repeat(100_000));
    let mail = full(&message);
    let files = mail.attachments;
    assert!(
        files.len() == MAX_ATTACHMENTS + 1
            && files[10] == "and 80 more"
            && files[0].chars().count() == MAX_NAME
    );
    assert_eq!(mail.subject.chars().count(), MAX_SUBJECT);
    // A preview as long as a book is only looked at briefly.
    let preview = json!({"id": "a1", "snippet": "<b>".repeat(1_000_000)});
    let before = worked();
    full(&preview);
    assert!(worked() - before < Duration::from_secs(1));
}

#[test]
fn a_style_is_read_once_however_often_the_parser_repeats_it() {
    // An unclosed `<b>` goes on in every later paragraph.
    let style = format!("font-size:0;{}", "a:b;".repeat(500));
    let text = "<p>x</p>".repeat(30_000);
    let html = format!("<p>Hi</p><p><b style='{style}'>x</p>{text}");
    // There was time for all of it. A busy computer may need another try.
    assert!((0..5).any(|_| {
        let mail = read(HTML, &html);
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
#[test]
fn a_slow_mail_ends_in_time() {
    let slow = format!("{}{}", formats(450), "<p>x".repeat(100_000));
    let before = worked();
    let mail = read(HTML, &slow);
    assert!(worked() - before < Duration::from_secs(8) && mail.cut);
    // Nothing is read after the time is up.
    let mut found = Found {
        incomplete: false,
        quoted: false,
        until: Instant::now(),
    };
    let text = from_html("<p>Hi</p>", &mut found);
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
                    for kind in [PLAIN, HTML] {
                        let before = worked();
                        read(kind, text);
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

#[test]
fn a_date_that_no_page_can_show_is_dropped() {
    let date = |message: Value| mail(&message, "t1", false).unwrap().date;
    let at = |ms: &str| date(json!({"id": "a1", "internalDate": ms}));
    assert_eq!(at("8640000000000000"), 8_640_000_000_000_000);
    assert_eq!(at("8640000000000001"), 0);
    assert_eq!(at(&u64::MAX.to_string()), 0);
}
