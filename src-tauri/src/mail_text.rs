//! Turns a message from the Gmail API into plain text for a small model. All
//! of it is untrusted: whoever wrote the mail chose every byte. Nothing here
//! loads anything, and no HTML leaves this file. The design is in
//! docs/gmail.md.
use crate::mail_html::{html_to_text, Line};
use base64::{
    alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine,
};
use reqwest::Url;
use serde_json::Value;
use std::time::{Duration, Instant};

const MAX_PARTS: usize = 100;
const MAX_DEPTH: usize = 10;
/// Of all parts together, before they are cleaned.
const MAX_SOURCE: usize = 1024 * 1024;
/// Of the text that is kept from one message.
const MAX_TEXT: usize = 20_000;
/// For all the HTML of one message. Real mail takes a small part of it.
const MAX_TIME: Duration = Duration::from_secs(3);
const MAX_NAME: usize = 100;
const MAX_SUBJECT: usize = 200;
const MAX_ATTACHMENTS: usize = 10;
/// Longer links, and those with parameters, say little and may name the reader.
const MAX_LINK: usize = 60;

// Without `Debug`, so that no log and no panic can hold a mail by accident.
#[derive(Clone, Default, PartialEq)]
pub struct Sender {
    /// What the sender calls itself. Empty if it doesn't say.
    pub name: String,
    pub address: String,
    /// The name holds another address, or the address has letters that can
    /// pass for others.
    pub suspicious: bool,
}
#[derive(Clone, Default, PartialEq)]
pub struct Mail {
    pub id: String,
    pub thread: String,
    pub from: Sender,
    pub subject: String,
    /// When Gmail got it, in milliseconds. Not what the sender claims.
    pub date: u64,
    /// The cleaned text, or Gmail's short preview if only headers were fetched.
    pub text: String,
    /// The text goes on, or a part of it was left out or couldn't be read.
    pub cut: bool,
    /// Something that looks like an earlier mail was left out. Whoever wrote
    /// the mail can make anything look like that.
    pub quoted: bool,
    /// Their names. The last entry says how many more there are, if any.
    pub attachments: Vec<String>,
    /// The user wrote it.
    pub own: bool,
    /// A newsletter, a receipt or another message that no person wrote.
    pub automatic: bool,
}
/// Reads a message in the form the API gives it. `None` if it has no usable ID.
pub fn mail(message: &Value) -> Option<Mail> {
    let id = |name: &str| message[name].as_str().filter(|id| is_id(id));
    let payload = &message["payload"];
    let header = |name: &str| header(payload, name);
    let labelled = |label: &str| {
        let mut labels = message["labelIds"].as_array().into_iter().flatten();
        labels.any(|l| l == label)
    };
    let mut mail = Mail {
        id: id("id")?.into(),
        thread: id("threadId")?.into(),
        from: sender(header("From").unwrap_or_default()),
        subject: line(header("Subject").unwrap_or_default(), MAX_SUBJECT),
        date: message["internalDate"]
            .as_str()
            .and_then(|date| date.parse().ok())
            .unwrap_or(0),
        own: labelled("SENT"),
        automatic: ["List-Unsubscribe", "List-Id"]
            .iter()
            .any(|name| header(name).is_some())
            || header("Auto-Submitted").is_some_and(|v| !v.trim().eq_ignore_ascii_case("no"))
            || header("Precedence").is_some_and(|v| {
                let bulk = ["bulk", "list", "junk"];
                bulk.iter().any(|b| v.trim().eq_ignore_ascii_case(b))
            }),
        ..Mail::default()
    };
    let until = Instant::now() + MAX_TIME;
    let mut found = Found {
        attachments: Vec::new(),
        incomplete: false,
        quoted: false,
        parts: 0,
        source: 0,
        until,
    };
    mail.text = text_of(payload, 0, &mut found);
    if mail.text.is_empty() {
        let preview = html_to_text(message["snippet"].as_str().unwrap_or(""), until).0;
        let preview: Vec<_> = preview.into_iter().map(|line| line.text).collect();
        mail.text = line(&preview.join(" "), 300);
    }
    if let Some((end, _)) = mail.text.char_indices().nth(MAX_TEXT) {
        mail.text.truncate(end);
        found.incomplete = true;
    }
    mail.cut = found.incomplete;
    mail.quoted = found.quoted;
    mail.attachments = found.attachments;
    if mail.attachments.len() > MAX_ATTACHMENTS {
        let more = mail.attachments.split_off(MAX_ATTACHMENTS).len();
        mail.attachments.push(format!("and {more} more"));
    }
    Some(mail)
}
/// IDs go into addresses, so nothing but plain letters and digits may pass.
pub fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn header<'a>(part: &'a Value, name: &str) -> Option<&'a str> {
    let mut headers = part["headers"].as_array().into_iter().flatten();
    let named = |h: &&Value| {
        h["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    };
    headers.find(named)?["value"].as_str()
}

struct Found {
    attachments: Vec<String>,
    incomplete: bool,
    quoted: bool,
    parts: usize,
    /// Bytes of text so far.
    source: usize,
    /// When to stop reading HTML.
    until: Instant,
}
/// The cleaned text of a part and all that is in it.
fn text_of(part: &Value, depth: usize, found: &mut Found) -> String {
    found.parts += 1;
    if found.parts > MAX_PARTS || depth > MAX_DEPTH {
        found.incomplete = true;
        return String::new();
    }
    let kind = part["mimeType"].as_str().unwrap_or("").to_ascii_lowercase();
    let name = part["filename"].as_str().unwrap_or("");
    let attached = header(part, "Content-Disposition")
        .is_some_and(|d| d.trim().to_ascii_lowercase().starts_with("attachment"));
    if !name.is_empty() || attached || kind == "message/rfc822" {
        let name = line(name, MAX_NAME);
        found.attachments.push(if name.is_empty() {
            "unnamed".into()
        } else {
            name
        });
        return String::new();
    }
    let parts = || part["parts"].as_array().into_iter().flatten();
    match kind.as_str() {
        "text/plain" => {
            let text = body(part, found);
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            let lines = text.split('\n').map(|line| Line {
                text: line.into(),
                reply: false,
            });
            clean(lines.collect(), found)
        }
        "text/html" => {
            let html = body(part, found);
            let (lines, incomplete) = html_to_text(&html, found.until);
            let text = clean(lines, found);
            // A reader sees something else than text then, or nothing.
            found.incomplete |= incomplete || text.is_empty() && !html.trim().is_empty();
            text
        }
        // The same mail in several forms. A mail program shows the last one it
        // can, and another one may say something else.
        "multipart/alternative" => {
            let mut text = String::new();
            for part in parts().rev() {
                let before = (found.incomplete, found.quoted);
                let other = text_of(part, depth + 1, found);
                if text.is_empty() {
                    text = other;
                } else {
                    (found.incomplete, found.quoted) = before;
                }
            }
            text
        }
        // An invitation comes with a text that says the same.
        "text/calendar" => String::new(),
        _ => {
            found.incomplete |= kind.starts_with("text/");
            let texts = parts().map(|part| text_of(part, depth + 1, found));
            let texts: Vec<_> = texts.filter(|text| !text.is_empty()).collect();
            texts.join("\n\n")
        }
    }
}
fn body(part: &Value, found: &mut Found) -> String {
    let body = &part["body"];
    let Some(data) = body["data"].as_str() else {
        // Gmail hands out very long texts separately, like attachments.
        found.incomplete |= body["attachmentId"].is_string();
        return String::new();
    };
    let kind = header(part, "Content-Type").unwrap_or("");
    let (mut text, whole) = decode(data, kind);
    let end = floor(&text, MAX_SOURCE.saturating_sub(found.source));
    found.incomplete |= !whole || end < text.len();
    text.truncate(end);
    found.source += end;
    text
}
/// Google's URL-safe base64, with or without the padding. Says whether all of
/// it could be read. What couldn't is marked with a replacement character.
fn decode(data: &str, kind: &str) -> (String, bool) {
    let config = GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true);
    let engine = GeneralPurpose::new(&alphabet::URL_SAFE, config);
    let Ok(bytes) = engine.decode(data.trim()) else {
        return (String::new(), false);
    };
    let bytes = match String::from_utf8(bytes) {
        // Encodings that switch with an escape character pass for plain text.
        Ok(text) => {
            let whole = !text.contains(['\u{fffd}', '\u{1b}']);
            return (text, whole);
        }
        Err(error) => error.into_bytes(),
    };
    let kind = kind.to_ascii_lowercase();
    let charset = kind.split_once("charset=").map_or("", |(_, name)| name);
    let charset = charset.trim_start_matches('"');
    let charset = charset.split(['"', ';', ' ']).next().unwrap_or("");
    // Like browsers, which read all of these as the last one.
    if ["us-ascii", "iso-8859-1", "latin1", "windows-1252"].contains(&charset) {
        let text: String = bytes.into_iter().map(western).collect();
        let whole = !text.contains('\u{fffd}');
        return (text, whole);
    }
    (String::from_utf8_lossy(&bytes).into(), false)
}
/// A byte of Windows' encoding for western Europe.
fn western(byte: u8) -> char {
    const OTHERS: [char; 32] = [
        '€', '\u{fffd}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{fffd}', 'Ž',
        '\u{fffd}', '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{fffd}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => OTHERS[usize::from(byte - 0x80)],
        _ => byte.into(),
    }
}
fn floor(text: &str, mut end: usize) -> usize {
    if end >= text.len() {
        return text.len();
    }
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Characters that show nothing or turn the text around, with which a mail can
/// say one thing to a person and another to a model.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
        || (c.is_control() && c != '\n')
}
/// One line of visible text, for names and subjects.
fn line(text: &str, most: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !invisible(*c))
        .collect();
    let text = text.split(' ').filter(|w| !w.is_empty());
    let text = text.collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}
fn sender(from: &str) -> Sender {
    let from = line(from, 1000);
    let (name, address) = match from.rsplit_once('<') {
        Some((name, rest)) => (name, rest.split('>').next().unwrap_or("")),
        None => ("", from.as_str()),
    };
    let name = line(name.trim().trim_matches('"').trim(), MAX_NAME);
    let address = line(address.trim(), 320);
    let lower = address.to_lowercase();
    // The address may be repeated as the name. Another one may not.
    let other =
        name.contains(['@', '＠', '﹫']) && name.trim_matches(['\'', '"']).to_lowercase() != lower;
    let plain = lower.is_ascii()
        && !lower.split(['@', '.']).any(|part| part.starts_with("xn--"))
        && lower.matches('@').count() == 1
        && !lower.contains([' ', ',']);
    Sender {
        suspicious: other || !plain,
        name,
        address,
    }
}

/// Leaves out earlier mails that the message quotes, and the long part of
/// links. Only what is clearly an earlier mail goes. Other quotes may be what
/// the message is about, such as an indented paragraph.
fn clean(mut lines: Vec<Line>, found: &mut Found) -> String {
    for line in &mut lines {
        let shown: String = line
            .text
            .chars()
            .map(|c| if c.is_whitespace() { ' ' } else { c })
            .filter(|c| !invisible(*c))
            .collect();
        let words = shown.split(' ').filter(|w| !w.is_empty()).map(short_links);
        line.text = words.collect::<Vec<_>>().join(" ");
    }
    let is_quote = |line: &Line| line.reply || line.text.starts_with('>');
    let passes_on = |line: &Line| {
        line.text.len() < 60 && line.text.to_lowercase().contains("forwarded message")
    };
    // Only below something that the sender wrote.
    let mut written = false;
    // The headers below this line belong to a mail that was passed on, which
    // is what the message is about.
    let mut forwarded = None;
    let end = (0..lines.len()).find(|&i| {
        if passes_on(&lines[i]) {
            forwarded = Some(i);
        }
        let passed_on = forwarded.is_some_and(|at| i - at <= 3);
        let ends = written && !passed_on && quoted_below(&lines[i..]);
        written |= !lines[i].text.is_empty() && !is_quote(&lines[i]);
        ends
    });
    let mut dropped = end.is_some();
    let mut kept: Vec<&str> = Vec::new();
    // Whether the quote that this line belongs to is left out.
    let mut quote = None;
    for line in &lines[..end.unwrap_or(lines.len())] {
        if is_quote(line) {
            let leave = *quote.get_or_insert_with(|| {
                !passes_on(line) && (drop_introduction(&mut kept) || line.reply)
            });
            dropped |= leave;
            if leave {
                continue;
            }
        } else if !line.text.is_empty() {
            quote = None;
        }
        kept.push(&line.text);
    }
    let text = joined(&kept);
    if text.is_empty() {
        // Nothing but quotes: better those than nothing.
        let all: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        return joined(&all);
    }
    found.quoted |= dropped;
    text
}
fn joined(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in lines.iter().map(|line| line.trim()) {
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        out.push_str(line);
    }
    out
}
/// Whether an earlier mail begins here, as Outlook and others put it: a
/// divider, or a block of its headers.
fn quoted_below(lines: &[Line]) -> bool {
    let first = lines[0].text.as_str();
    let named = first.trim_matches(['-', '_', ' ', '*']);
    let divider = first.starts_with("--") && first.ends_with("--");
    if divider && ["Original Message", "Original message", "Reply message"].contains(&named) {
        return true;
    }
    let has = |names: &[&str]| {
        let headers = lines.iter().map(|line| line.text.trim_start_matches('*'));
        let mut headers = headers.filter(|line| !line.is_empty()).take(6);
        headers.any(|line| names.iter().any(|name| line.starts_with(name)))
    };
    first.trim_start_matches('*').starts_with("From:")
        && has(&["Sent:", "Date:"])
        && has(&["Subject:"])
}
/// "On Mon, 3 Mar 2025, Sam wrote:", over up to two lines. Says whether there
/// was one.
fn drop_introduction(kept: &mut Vec<&str>) -> bool {
    let blank = kept.iter().rev().take(5);
    let blank = blank.take_while(|l| l.is_empty()).count();
    let Some(at) = (kept.len() - blank).checked_sub(1) else {
        return false;
    };
    let line = kept[at];
    let before = at.checked_sub(1).map_or("", |i| kept[i]);
    let goes_on = before.starts_with("On ") && !before.ends_with(['.', '!', '?', ':']);
    if goes_on && !line.starts_with("On ") && introduces(&format!("{before} {line}")) {
        kept.truncate(at - 1);
    } else if introduces(line) {
        kept.truncate(at);
    } else {
        return false;
    }
    true
}
/// Whether a line tells who wrote something and when, or from which address.
/// Many lines before an indented paragraph end with a colon too.
fn introduces(line: &str) -> bool {
    const WROTE: [&str; 12] = [
        "wrote",
        "schrieb",
        "a écrit",
        "escribió",
        "ha scritto",
        "escreveu",
        "schreef",
        "skrev",
        "napisał",
        "написал",
        "kirjoitti",
        "yazdı",
    ];
    let Some(line) = line.strip_suffix(':').filter(|l| l.len() <= 400) else {
        return false;
    };
    let line = line.trim_end().to_lowercase();
    let digits = |word: &str| word.bytes().filter(u8::is_ascii_digit).count();
    // A year, a time or a date in numbers.
    let mut words = line.split([' ', ',', '年']);
    let date = words.any(|word| {
        let year = word.starts_with("19") || word.starts_with("20");
        let word = word.trim_end_matches('.');
        year && word.len() == 4 && digits(word) == 4
            || digits(word) >= 3 && word.contains([':', '/', '.', '-'])
    });
    let address = line.split(' ').any(|word| {
        let site = word.split_once('@').map_or("", |(_, site)| site);
        site.contains('.')
    });
    let wrote = WROTE.iter().any(|wrote| line.contains(wrote));
    let says_so = WROTE.iter().any(|wrote| line.ends_with(wrote)) && digits(&line) > 0;
    date && address || wrote && (date || address) || says_so
}
/// Keeps short links as they are, and only the site of others.
fn short_links(word: &str) -> String {
    // Only ASCII changes, so the places stay the same.
    let lower = word.to_ascii_lowercase();
    let mut starts: Vec<usize> = ["http:", "https:", "www."]
        .iter()
        .flat_map(|start| lower.match_indices(start).map(|(at, _)| at))
        .collect();
    starts.sort_unstable();
    let mut out = String::new();
    let mut done = 0;
    for at in starts {
        // Inside the link before it.
        if at < done {
            continue;
        }
        let end = word[at..].find(['<', '>', ')', ']', '"']);
        let end = end.map_or(word.len(), |end| at + end);
        out.push_str(&word[done..at]);
        out.push_str(&short_link(&word[at..end]));
        done = end;
    }
    out + &word[done..]
}
fn short_link(link: &str) -> String {
    // A browser takes `\` for `/`, and what stands before an @ is not the site.
    if link.len() <= MAX_LINK && !link.contains(['?', '#', '\\', '@']) {
        return link.into();
    }
    let whole = if link.to_ascii_lowercase().starts_with("www.") {
        format!("https://{link}")
    } else {
        link.into()
    };
    // The same rules as a browser's.
    match Url::parse(&whole).ok().as_ref().and_then(Url::host_str) {
        Some(site) => format!("[link to {}]", line(site, 80)),
        None => "[link]".into(),
    }
}

#[cfg(test)]
#[path = "mail_text_tests.rs"]
mod tests;
