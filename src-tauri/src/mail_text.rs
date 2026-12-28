//! Turns a message from Google's MCP server into plain text for a small model.
//! All of it is untrusted: whoever wrote the mail chose every byte. Nothing
//! here loads anything, and no HTML leaves this file. The design is in
//! docs/gmail.md.
use crate::{
    mail_html::{html_to_text, Line},
    mail_question::month_start,
};
use reqwest::Url;
use serde_json::Value;
use std::time::{Duration, Instant};

/// Bytes of a text before it is cleaned.
const MAX_SOURCE: usize = 1024 * 1024;
/// Of the text that is kept from one message.
const MAX_TEXT: usize = 20_000;
/// For all the HTML of one message. Real mail takes a small part of it.
const MAX_TIME: Duration = Duration::from_secs(3);
const MAX_NAME: usize = 100;
const MAX_SUBJECT: usize = 200;
const MAX_ATTACHMENTS: usize = 10;
/// Bytes of Gmail's short preview that are looked at.
const MAX_PREVIEW: usize = 2000;
/// Entries of a message's other lists that are looked at.
const MAX_ENTRIES: usize = 200;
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
    /// When Gmail got it, in milliseconds. If Google leaves that out, the date
    /// that it gives for the message. 0 if there is none.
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
    /// Gmail sorts it as a promotion, an update or the like, or its address
    /// takes no replies.
    pub automatic: bool,
}
/// Reads a message in the form the server gives it. `full` says that its text
/// was asked for, not only the preview. `None` if it has no usable ID.
pub fn mail(message: &Value, thread: &str, full: bool) -> Option<Mail> {
    let text = |name: &str| message[name].as_str().unwrap_or("");
    let list = |name: &str| {
        let list = message[name].as_array().into_iter().flatten();
        list.take(MAX_ENTRIES)
    };
    let labelled = |label: &str| list("labelIds").any(|l| l == label);
    let from = from(message);
    let name = from.address.to_lowercase();
    let name = name
        .split('@')
        .next()
        .unwrap_or("")
        .replace(['-', '_', '.'], "");
    let mut mail = Mail {
        id: Some(text("id")).filter(|id| is_id(id))?.into(),
        thread: Some(thread).filter(|id| is_id(id))?.into(),
        subject: line(text("subject"), MAX_SUBJECT),
        date: text("internalDate")
            .parse()
            .ok()
            .or_else(|| moment(text("date")))
            .filter(|&date: &u64| date <= MAX_DATE)
            .unwrap_or(0),
        own: labelled("SENT"),
        automatic: ["PROMOTIONS", "SOCIAL", "UPDATES", "FORUMS"]
            .iter()
            .any(|group| labelled(&format!("CATEGORY_{group}")))
            || ["noreply", "donotreply", "mailerdaemon"]
                .iter()
                .any(|no| name.contains(no)),
        from,
        ..Mail::default()
    };
    let mut found = Found {
        incomplete: false,
        quoted: false,
        until: Instant::now() + MAX_TIME,
    };
    if full {
        // A mail program shows the HTML if there is one, and the other text may
        // say something else.
        mail.text = from_html(text("htmlBody"), &mut found);
        if mail.text.is_empty() {
            mail.text = from_plain(text("plaintextBody"), &mut found);
        }
    }
    if mail.text.is_empty() {
        let preview = text("snippet");
        let preview = &preview[..floor(preview, MAX_PREVIEW)];
        let preview = html_to_text(preview, found.until).0;
        let preview: Vec<_> = preview.into_iter().map(|line| line.text).collect();
        mail.text = line(&preview.join(" "), 300);
        // The text was asked for and isn't here, whether or not it has one.
        found.incomplete |= full;
    }
    if let Some((end, _)) = mail.text.char_indices().nth(MAX_TEXT) {
        mail.text.truncate(end);
        found.incomplete = true;
    }
    mail.cut = found.incomplete;
    mail.quoted = found.quoted;
    let attached = message["attachments"].as_array().map_or(0, Vec::len);
    let names = list("attachments").take(MAX_ATTACHMENTS);
    mail.attachments = names
        .map(
            |file| match line(file["filename"].as_str().unwrap_or(""), MAX_NAME) {
                name if name.is_empty() => "unnamed".into(),
                name => name,
            },
        )
        .collect();
    if attached > MAX_ATTACHMENTS {
        mail.attachments
            .push(format!("and {} more", attached - MAX_ATTACHMENTS));
    }
    Some(mail)
}
/// Who wrote it. Google gives the address and the name apart.
fn from(message: &Value) -> Sender {
    let from = sender(message["sender"].as_str().unwrap_or(""));
    if !from.name.is_empty() {
        return from;
    }
    let names = message["addressDisplayNames"].as_array();
    let names = names.into_iter().flatten().take(MAX_ENTRIES);
    let mut names = names.filter_map(|entry| {
        let address = line(entry["emailAddress"].as_str()?, 320);
        let same = address.to_lowercase() == from.address.to_lowercase();
        entry["displayName"].as_str().filter(|_| same)
    });
    let Some(name) = names.next() else {
        return from;
    };
    // The same address with another name, such as among the recipients.
    let other = names.any(|n| n != name);
    let mut from = known_as(name, &from.address);
    from.suspicious |= other;
    from
}
/// The latest time that a page can show, in milliseconds.
const MAX_DATE: u64 = 8_640_000_000_000_000;
/// A time such as `2026-12-27T09:30:00Z`, in milliseconds.
pub fn moment(text: &str) -> Option<u64> {
    let (day, time) = text.strip_suffix('Z')?.split_once('T')?;
    let numbers = |text: &str, mark: char| -> Option<[u64; 3]> {
        let digits = |n: &&str| n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit());
        let mut numbers = text
            .split(mark)
            .map(|n| Some(n).filter(digits)?.parse().ok());
        let found = [numbers.next()??, numbers.next()??, numbers.next()??];
        numbers.next().is_none().then_some(found)
    };
    let [year, month, day] = numbers(day, '-')?;
    let [hour, minute, second] = numbers(time.split('.').next()?, ':')?;
    let real = year >= 1970
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;
    let days = || month_start(year, month - 1) + (day - 1) * 24 * 60 * 60;
    real.then(|| (days() + hour * 3600 + minute * 60 + second) * 1000)
}
/// IDs go into addresses, so nothing but plain letters and digits may pass.
pub fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

struct Found {
    incomplete: bool,
    quoted: bool,
    /// When to stop reading HTML.
    until: Instant,
}
fn from_plain(text: &str, found: &mut Found) -> String {
    let text = source(text, found);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines = text.split('\n').map(|line| Line {
        text: line.into(),
        reply: false,
    });
    clean(lines.collect(), found)
}
fn from_html(html: &str, found: &mut Found) -> String {
    let html = source(html, found);
    let (lines, incomplete) = html_to_text(html, found.until);
    let text = clean(lines, found);
    // A reader sees something else than text then, or nothing.
    found.incomplete |= incomplete || text.is_empty() && !html.trim().is_empty();
    text
}
/// As much of a text as is read.
fn source<'a>(text: &'a str, found: &mut Found) -> &'a str {
    let end = floor(text, MAX_SOURCE);
    // The marks of letters that couldn't be read, and of an encoding that
    // passes for plain text.
    found.incomplete |= end < text.len() || text.contains(['\u{fffd}', '\u{1b}']);
    &text[..end]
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
    known_as(name, address)
}
fn known_as(name: &str, address: &str) -> Sender {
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
/// Whether a line says that someone wrote something, and when or from which
/// address.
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
    wrote && (date || address)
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
