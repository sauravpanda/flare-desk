//! Turns a message from the Gmail API into plain text for a small model. All
//! of it is untrusted: whoever wrote the mail chose every byte. Nothing here
//! loads anything, and no HTML leaves this file. The design is in
//! docs/gmail.md.
use base64::{
    alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine,
};
use serde_json::Value;

const MAX_PARTS: usize = 100;
const MAX_DEPTH: usize = 10;
/// Of a part, before it is cleaned.
const MAX_SOURCE: usize = 1024 * 1024;
/// Of the text that is kept from one message.
const MAX_TEXT: usize = 20_000;
const MAX_NESTED: usize = 200;
const MAX_NAME: usize = 100;
const MAX_SUBJECT: usize = 200;
const MAX_ATTACHMENTS: usize = 10;
/// Longer links, and those with parameters, say little and may name the reader.
const MAX_LINK: usize = 60;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sender {
    /// What the sender calls itself. Empty if it doesn't say.
    pub name: String,
    pub address: String,
    /// The name holds another address, or the address has letters that can
    /// pass for others.
    pub suspicious: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mail {
    pub id: String,
    pub thread: String,
    pub from: Sender,
    pub subject: String,
    /// When Gmail got it, in milliseconds. Not what the sender claims.
    pub date: u64,
    /// The cleaned text, or Gmail's short preview if only headers were fetched.
    pub text: String,
    /// The text goes on, or a part of it couldn't be read.
    pub cut: bool,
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
    let mut found = Found::default();
    collect(payload, 0, &mut found);
    mail.attachments = found.attachments;
    let plain = clean(&found.plain);
    let html = || clean(&html_to_text(&found.html));
    // Some senders put only "Your program can't show this" into the plain part.
    let (text, cut) = if plain.0.trim().is_empty() {
        html()
    } else if plain.0.len() < 200 && !found.html.is_empty() {
        let html = html();
        if html.0.len() > 3 * plain.0.len() {
            html
        } else {
            plain
        }
    } else {
        plain
    };
    mail.cut = cut || found.incomplete;
    mail.text = text;
    if mail.text.is_empty() {
        mail.text = line(&entities(message["snippet"].as_str().unwrap_or("")), 300);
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

#[derive(Default)]
struct Found {
    plain: String,
    html: String,
    attachments: Vec<String>,
    incomplete: bool,
    parts: usize,
}
fn collect(part: &Value, depth: usize, found: &mut Found) {
    found.parts += 1;
    if found.parts > MAX_PARTS || depth > MAX_DEPTH {
        found.incomplete = true;
        return;
    }
    let kind = part["mimeType"].as_str().unwrap_or("").to_ascii_lowercase();
    let name = part["filename"].as_str().unwrap_or("");
    let attached = header(part, "Content-Disposition")
        .is_some_and(|d| d.trim().to_ascii_lowercase().starts_with("attachment"));
    if !name.is_empty() || attached || kind == "message/rfc822" {
        if found.attachments.len() < MAX_ATTACHMENTS {
            let name = line(name, MAX_NAME);
            found.attachments.push(if name.is_empty() {
                "unnamed".into()
            } else {
                name
            });
        }
        return;
    }
    let text = match kind.as_str() {
        "text/plain" => &mut found.plain,
        "text/html" => &mut found.html,
        _ => {
            for part in part["parts"].as_array().into_iter().flatten() {
                collect(part, depth + 1, found);
            }
            return;
        }
    };
    let body = &part["body"];
    let Some(data) = body["data"].as_str() else {
        // Gmail hands out very long texts separately, like attachments.
        found.incomplete |= body["attachmentId"].is_string();
        return;
    };
    let decoded = decode(data);
    let end = floor(&decoded, MAX_SOURCE.saturating_sub(text.len()));
    found.incomplete |= end < decoded.len();
    text.push_str(&decoded[..end]);
    text.push('\n');
}
/// Google's URL-safe base64, with or without the padding. What can't be read
/// is left out.
fn decode(data: &str) -> String {
    let config = GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true);
    let engine = GeneralPurpose::new(&alphabet::URL_SAFE, config);
    let bytes = engine.decode(data.trim()).unwrap_or_default();
    String::from_utf8_lossy(&bytes).replace('\u{fffd}', "")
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
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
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
    let other = name.contains('@') && name.trim_matches(['\'', '"']).to_lowercase() != lower;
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

/// What to do with an element's text.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    No,
    Quoted,
}
/// The visible text of an HTML mail. Quoted replies get the `>` of a plain
/// text mail, so that `clean` treats both alike.
fn html_to_text(html: &str) -> String {
    const SILENT: [&str; 9] = [
        "script", "style", "head", "title", "template", "noscript", "svg", "object", "select",
    ];
    const BLOCKS: [&str; 24] = [
        "address",
        "article",
        "aside",
        "blockquote",
        "br",
        "center",
        "dd",
        "div",
        "dl",
        "dt",
        "footer",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "li",
        "p",
        "section",
        "table",
        "tr",
    ];
    // Elements that never have an end, so nothing can be inside them.
    const EMPTY: [&str; 12] = [
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "wbr",
    ];
    let mut out = Lines::default();
    // Elements that hide or quote what is in them, and how many elements of
    // the same name are open inside each.
    let mut special: Vec<(String, Shown, usize)> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let hidden = special.iter().any(|(_, shown, _)| *shown == Shown::No);
        let quoted = special.iter().any(|(_, shown, _)| *shown == Shown::Quoted);
        let text_end = rest.find('<').unwrap_or(rest.len());
        if text_end > 0 {
            if !hidden {
                out.text(&entities(&rest[..text_end]), quoted);
            }
            rest = &rest[text_end..];
            continue;
        }
        if rest.starts_with("<!--") {
            // `<!-->` and `<!--->` are whole comments to a browser. Text after
            // one is visible there, so it must be here too.
            rest = if let Some(after) = rest.strip_prefix("<!-->") {
                after
            } else if let Some(after) = rest.strip_prefix("<!--->") {
                after
            } else {
                rest[4..].split_once("-->").map_or("", |(_, after)| after)
            };
            continue;
        }
        let closing = rest.starts_with("</");
        let start = if closing { 2 } else { 1 };
        if !rest[start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            if closing || rest.starts_with("<!") || rest.starts_with("<?") {
                rest = rest.split_once('>').map_or("", |(_, after)| after);
            } else {
                if !hidden {
                    out.text("<", quoted);
                }
                rest = &rest[1..];
            }
            continue;
        }
        let (tag, after) = tag(&rest[start..]);
        rest = after;
        if BLOCKS.contains(&tag.name.as_str()) && !hidden {
            out.end();
        } else if ["td", "th"].contains(&tag.name.as_str()) && !hidden {
            out.text(" ", quoted);
        }
        if closing {
            if let Some(at) = special.iter().rposition(|(name, _, _)| *name == tag.name) {
                if special[at].2 == 0 {
                    special.truncate(at);
                } else {
                    special[at].2 -= 1;
                }
            }
            continue;
        }
        // A paragraph ends where the next one begins.
        if tag.name == "p" && special.last().is_some_and(|(name, _, _)| name == "p") {
            special.pop();
        }
        if EMPTY.contains(&tag.name.as_str()) {
            continue;
        }
        let shown = if SILENT.contains(&tag.name.as_str()) || tag.hides() {
            Some(Shown::No)
        } else if tag.name == "blockquote" {
            Some(Shown::Quoted)
        } else {
            None
        };
        if ["script", "style", "title"].contains(&tag.name.as_str()) {
            // What is inside isn't HTML, so only its own end counts.
            rest = after_end(rest, &tag.name);
        } else if let Some(shown) = shown {
            // Nobody nests this deep, except to make this lose track.
            if special.len() == MAX_NESTED {
                break;
            }
            special.push((tag.name, shown, 0));
        } else if let Some((_, _, inside)) = special
            .iter_mut()
            .rev()
            .find(|(name, _, _)| *name == tag.name)
        {
            *inside += 1;
        }
    }
    out.done
}
fn after_end<'a>(html: &'a str, name: &str) -> &'a str {
    let mut rest = html;
    while let Some((_, after)) = rest.split_once("</") {
        let end = after.get(..name.len());
        if end.is_some_and(|end| end.eq_ignore_ascii_case(name)) {
            return after.split_once('>').map_or("", |(_, after)| after);
        }
        rest = after;
    }
    ""
}
#[derive(Default)]
struct Lines {
    done: String,
    /// The current line has text already.
    begun: bool,
}
impl Lines {
    fn text(&mut self, text: &str, quoted: bool) {
        for (i, word) in text.split(char::is_whitespace).enumerate() {
            if i > 0 && self.begun && !self.done.ends_with(' ') {
                self.done.push(' ');
            }
            if word.is_empty() {
                continue;
            }
            if !self.begun && quoted {
                self.done.push_str("> ");
            }
            self.begun = true;
            self.done.push_str(word);
        }
    }
    fn end(&mut self) {
        self.done.push('\n');
        self.begun = false;
    }
}
struct Tag {
    name: String,
    attributes: Vec<(String, String)>,
}
/// Reads a tag from after its `<` or `</`, and returns what follows it.
fn tag(html: &str) -> (Tag, &str) {
    let end = html
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(html.len());
    let mut tag = Tag {
        name: html[..end].to_ascii_lowercase(),
        attributes: Vec::new(),
    };
    let mut rest = &html[end..];
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return (tag, "");
        }
        if let Some(after) = rest.strip_prefix('>') {
            return (tag, after);
        }
        // A name may begin with `=`, which also keeps this loop moving.
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let end = rest[first..]
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))
            .map_or(rest.len(), |end| first + end);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            (value, rest) = match quote {
                Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
                None => {
                    let end = after.find(|c: char| c.is_whitespace() || c == '>');
                    after.split_at(end.unwrap_or(after.len()))
                }
            };
        }
        if tag.attributes.len() < 100 {
            tag.attributes.push((name, entities(value)));
        }
    }
}
impl Tag {
    /// Whether a reader wouldn't see it: the usual ways to hide text in a mail.
    /// Styles that are set elsewhere in the mail aren't looked at.
    fn hides(&self) -> bool {
        let value = |name: &str| {
            let mut found = self.attributes.iter().filter(|(n, _)| n == name);
            found.next().map(|(_, value)| value.to_ascii_lowercase())
        };
        if value("hidden").is_some() {
            return true;
        }
        let style: String = value("style").unwrap_or_default();
        let style: String = style.chars().filter(|c| !c.is_whitespace()).collect();
        style.split(';').any(|rule| {
            let Some((name, value)) = rule.split_once(':') else {
                return false;
            };
            let value = value.trim_end_matches("!important");
            let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
            let number: Option<f32> = number.parse().ok();
            match name {
                "display" => value == "none",
                "visibility" => matches!(value, "hidden" | "collapse"),
                "mso-hide" => value == "all",
                "opacity" => number.is_some_and(|n| n < 0.1),
                "font-size" => number.is_some_and(|n| {
                    n < 2.0 && !value.ends_with("em") && !value.ends_with('%') || n < 0.1
                }),
                "max-height" | "max-width" => number == Some(0.0),
                "color" => value == "transparent",
                "text-indent" | "left" | "top" | "margin-left" => {
                    number.is_some_and(|n| n <= -500.0)
                }
                _ => false,
            }
        })
    }
}
/// Replaces the character references that mails really use.
fn entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let known = end.and_then(|end| {
            let name = &rest[..end];
            let number = name.strip_prefix('#').map(|n| {
                match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => n.parse(),
                }
                .ok()
                .and_then(char::from_u32)
            });
            let c = match number {
                Some(number) => number?,
                None => match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" | "lsquo" | "rsquo" => '\'',
                    "nbsp" | "ensp" | "emsp" | "thinsp" => ' ',
                    "zwnj" | "zwj" | "shy" | "lrm" | "rlm" => '\u{200b}',
                    "ldquo" | "rdquo" | "bdquo" => '"',
                    "ndash" => '–',
                    "mdash" => '—',
                    "hellip" => '…',
                    "bull" | "middot" => '·',
                    "euro" => '€',
                    "pound" => '£',
                    "yen" => '¥',
                    "cent" => '¢',
                    "copy" => '©',
                    "reg" => '®',
                    "trade" => '™',
                    "deg" => '°',
                    "times" => '×',
                    "eacute" => 'é',
                    "egrave" => 'è',
                    "agrave" => 'à',
                    "ccedil" => 'ç',
                    "ntilde" => 'ñ',
                    "auml" => 'ä',
                    "ouml" => 'ö',
                    "uuml" => 'ü',
                    "Auml" => 'Ä',
                    "Ouml" => 'Ö',
                    "Uuml" => 'Ü',
                    "szlig" => 'ß',
                    _ => return None,
                },
            };
            Some((c, end))
        });
        match known {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// Leaves out what isn't the message itself: earlier mails quoted below it, the
/// signature, and long links. Says whether the text was too long.
fn clean(text: &str) -> (String, bool) {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        // "-- " ends the message, and the space at its end is part of that.
        if raw == "-- " {
            lines.push(raw.into());
            continue;
        }
        let shown: String = raw
            .chars()
            .map(|c| {
                if c != '\n' && c.is_whitespace() {
                    ' '
                } else {
                    c
                }
            })
            .filter(|c| !invisible(*c))
            .collect();
        let words = shown.split(' ').filter(|w| !w.is_empty()).map(short_link);
        lines.push(words.collect::<Vec<_>>().join(" "));
    }
    let whole = lines.clone();
    // Only below something that the sender wrote.
    let mut written = false;
    // The headers below this line belong to a mail that was passed on, which
    // is what the message is about.
    let mut forwarded = None;
    let end = (0..lines.len()).find(|&i| {
        if lines[i].to_lowercase().contains("forwarded message") && lines[i].len() < 60 {
            forwarded = Some(i);
        }
        let passed_on = forwarded.is_some_and(|at| i - at <= 3);
        let ends = written && (lines[i] == "-- " || !passed_on && quoted_below(&lines[i..]));
        written |= !lines[i].is_empty() && !lines[i].starts_with('>');
        ends
    });
    lines.truncate(end.unwrap_or(lines.len()));
    // Quoted lines, and the "On Monday, Sam wrote:" before them.
    let mut kept: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with('>') {
            kept.push(line.clone());
        } else if i == 0 || !lines[i - 1].starts_with('>') {
            drop_introduction(&mut kept);
        }
    }
    kept.retain(|line| !sent_from(line));
    let mut text = joined(&kept);
    if text.is_empty() {
        // Nothing but quotes: better those than nothing.
        text = joined(&whole);
    }
    let end = text.char_indices().nth(MAX_TEXT).map(|(at, _)| at);
    if let Some(end) = end {
        text.truncate(end);
    }
    (text, end.is_some())
}
fn joined(lines: &[String]) -> String {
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
fn quoted_below(lines: &[String]) -> bool {
    let first = lines[0].trim_matches(['-', '_', ' ', '*']);
    let divider = lines[0].starts_with("--") && lines[0].ends_with("--");
    if divider && ["Original Message", "Original message", "Reply message"].contains(&first) {
        return true;
    }
    let mut headers = lines.iter().filter(|l| !l.is_empty()).take(6);
    let starts = |line: &String, names: &[&str]| {
        let line = line.trim_start_matches('*');
        names.iter().any(|name| line.starts_with(name))
    };
    lines[0].trim_start_matches('*').starts_with("From:")
        && headers.any(|l| starts(l, &["Sent:", "Date:"]))
        && lines
            .iter()
            .filter(|l| !l.is_empty())
            .take(6)
            .any(|l| starts(l, &["Subject:"]))
}
/// "On Mon, 3 Mar 2025, Sam wrote:", in any language and over up to two lines.
fn drop_introduction(kept: &mut Vec<String>) {
    let blank = kept.iter().rev().take(5);
    let blank = blank.take_while(|l| l.is_empty()).count();
    let last = kept.len() - blank;
    let Some(at) = last.checked_sub(1) else {
        return;
    };
    let line = &kept[at];
    let tells = |l: &str| l.contains(|c: char| c.is_ascii_digit()) || l.contains('@');
    if !line.ends_with(':') || line.len() > 250 {
        return;
    }
    let before = at.checked_sub(1).map(|i| kept[i].as_str()).unwrap_or("");
    if before.starts_with("On ") && before.len() < 250 && tells(before) {
        kept.truncate(at - 1);
    } else if tells(line) {
        kept.truncate(at);
    }
}
fn sent_from(line: &str) -> bool {
    let line = line.trim();
    line.len() < 60 && (line.starts_with("Sent from my ") || line.starts_with("Get Outlook for "))
}
/// Keeps a short link as it is, and only the site of a long one.
fn short_link(word: &str) -> String {
    let Some(at) = word.find("https://").or_else(|| word.find("http://")) else {
        return word.into();
    };
    let link = word[at..]
        .find(['>', ')', ']', '"'])
        .map_or(&word[at..], |end| &word[at..at + end]);
    if link.len() <= MAX_LINK && !link.contains(['?', '#']) {
        return word.into();
    }
    let site = link.split_once("://").map_or("", |(_, rest)| rest);
    let site = site.split(['/', '?', '#']).next().unwrap_or("");
    // What stands before an @ is not the site.
    let site = site.rsplit('@').next().unwrap_or("");
    let after = &word[at + link.len()..];
    format!("{}[link to {}]{}", &word[..at], line(site, 80), after)
}

#[cfg(test)]
#[path = "mail_text_tests.rs"]
mod tests;
