//! Things the user can do with a text they already have, such as an email or a
//! letter: highlight its key points, explain it or draft a reply.
//!
//! The text is attached to the user's message (`context` with the kind `text`).
//! Somebody else may have written it, so it is treated like mail: the model
//! gets no tools and nothing of the conversation beside it, and a conversation
//! with such a text never gets a folder. A text that doesn't fit the model's
//! context is read in parts, or the answer says how much of it was used.
use crate::{contract::*, tools::estimate_tokens};
use serde_json::Value;
use std::{collections::HashSet, ops::Range};

/// The most characters a text may have, as in src/browser-context.ts.
pub const MAX_TEXT_CHARS: usize = 12_000;
/// The most characters of what a reply should say.
const MAX_SAY_CHARS: usize = 300;
/// Who the text came from. The page may name no other.
const SOURCES: [&str; 4] = ["pasted", "camera", "photo", "shared"];
/// The turn markers, and what `runtime::render` adds to the system prompt.
const AROUND: usize = 60;
/// Room for a part even in a context too small for one. The runtime then says
/// that it doesn't fit.
const LEAST: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAction {
    /// Highlights the key points. Older versions wrote a summary instead, and
    /// their conversations have the same name for it.
    Summary,
    Explain,
    Reply,
}
impl TextAction {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "summary" => Self::Summary,
            "explain" => Self::Explain,
            "reply" => Self::Reply,
            _ => return None,
        })
    }
}
/// The text attached to a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attached<'a> {
    pub text: &'a str,
    /// What to do with it. A question about the text has none.
    pub action: Option<TextAction>,
    /// What the reply should say, in the user's words.
    pub say: &'a str,
}
pub fn attached(m: &Message) -> Option<Attached<'_>> {
    let context = m.context.as_ref().filter(|c| c["kind"] == "text")?;
    Some(Attached {
        text: context["text"].as_str()?,
        action: context["action"].as_str().and_then(TextAction::named),
        say: context["say"].as_str().unwrap_or("").trim(),
    })
}
/// Whether the page sent a text in the form that this version understands.
pub fn valid(context: &Value) -> bool {
    let short = |text: &str, most: usize| text.chars().count() <= most;
    context["text"]
        .as_str()
        .is_some_and(|text| !text.trim().is_empty() && short(text, MAX_TEXT_CHARS))
        && context["source"]
            .as_str()
            .is_some_and(|source| SOURCES.contains(&source))
        && match &context["action"] {
            Value::Null => true,
            action => action.as_str().and_then(TextAction::named).is_some(),
        }
        // Without knowing what to say, a small model answers as the wrong person
        // or agrees to things: see docs/quality-gates.md.
        && match &context["say"] {
            Value::Null => context["action"] != "reply",
            say => say
                .as_str()
                .is_some_and(|say| !say.trim().is_empty() && short(say, MAX_SAY_CHARS)),
        }
}
/// Removes what the user can't see from attached texts, before they are stored,
/// shown or read by a model.
pub fn show_all(c: &mut Conversation) {
    if latest(c).is_none() {
        return;
    }
    c.title = shown(&c.title);
    for m in &mut c.messages {
        let Some(context) = m.context.as_mut().filter(|c| c["kind"] == "text") else {
            continue;
        };
        for key in ["text", "say"] {
            if let Some(Value::String(text)) = context.get_mut(key) {
                *text = shown(text);
            }
        }
        // It repeats what the reply should say.
        m.content = shown(&m.content);
    }
}
fn shown(text: &str) -> String {
    let plain = |c| match c {
        '\t' => Some(' '),
        '\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => Some('\n'),
        c => (!crate::capture::invisible(c)).then_some(c),
    };
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(plain)
        .collect()
}
/// The latest text in the conversation.
pub fn latest(c: &Conversation) -> Option<Attached<'_>> {
    c.messages.iter().rev().find_map(attached)
}
/// How a text is worked through.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    /// What the model gets to read, in order, one part at a time.
    pub parts: Vec<&'a str>,
    /// The parts are not the whole text.
    pub cut: bool,
}
/// The parts of a text that fit a context of `context` tokens beside `beside`,
/// which is all else that the model reads then.
pub fn plan<'a>(asked: &Attached<'a>, context: usize, beside: &[&str]) -> Plan<'a> {
    let reply = (context / 4).clamp(64, 512);
    let used: usize = beside.iter().map(|text| estimate_tokens(text)).sum();
    let mut room = context.saturating_sub(reply + AROUND + used);
    if asked.action == Some(TextAction::Explain) {
        // An explanation is often longer than its text. The runtime's longest
        // reply is a quarter of the context, or 256 tokens.
        let short = (context / 4).max(256) * 3 / 4;
        // A little more is better than a part that is torn out of its text.
        let whole = estimate_tokens(asked.text) <= short * 4 / 3;
        room = room.min(if whole { short * 4 / 3 } else { short });
    }
    let room = room.max(LEAST);
    let mut parts = split(asked.text, room);
    // One reply can't be written in parts, and neither can an answer in chat.
    let one = matches!(asked.action, None | Some(TextAction::Reply));
    let cut = one && parts.len() > 1;
    if one {
        parts.truncate(1);
    }
    Plan { parts, cut }
}
/// Splits a text at paragraphs where it can, else at lines, sentences and
/// words. No part is longer than `room` tokens, and nothing but white space is
/// lost between them.
fn split(text: &str, room: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while estimate_tokens(rest) > room {
        let (part, after) = cut(rest, room);
        // What is left would make no sense alone, such as a letter's last line.
        let size = estimate_tokens(rest);
        if size <= room * 4 / 3 {
            let (half, other) = cut(rest, size * 5 / 8);
            if estimate_tokens(other) <= room {
                parts.push(half);
                rest = other;
                break;
            }
        }
        parts.push(part);
        rest = after;
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}
/// The start of a text, of at most `room` tokens, and the rest.
fn cut(text: &str, room: usize) -> (&str, &str) {
    let fits = crate::tools::fitting(text, room);
    let head = &text[..fits];
    // Not so early that a tiny part goes on its own.
    let after = |mark: &str| {
        let at = head.rfind(mark)? + mark.len();
        (at >= fits / 2).then_some(at)
    };
    let sentence = ["\n", ". ", "! ", "? "];
    let end = after("\n\n")
        .or_else(|| sentence.into_iter().filter_map(after).max())
        .or_else(|| after(" "))
        .unwrap_or(fits);
    (text[..end].trim_end(), text[end..].trim_start())
}

/// What the model is told about every text. The user's own instructions for
/// Flare are for chats, and would take room from the text.
pub const SYSTEM: &str =
    "You help the user with texts that other people wrote. Use only what the text says.";
/// What an answer says it was made from when it used only the first part.
pub const THE_TEXT: &str = "your text";

/// The text comes first: a small model follows what it read last, and that
/// must not be the text.
fn with_text(text: &str, ask: &str) -> String {
    let text = crate::tools::neutralize(text);
    format!("Text:\n\"\"\"\n{text}\n\"\"\"\n\n{ask}")
}
/// The wording was chosen by reading what the models made of the texts in
/// tests/fixtures/text-actions-v1.json: see docs/quality-gates.md. For the key
/// points it gives quotes, which `Finder` then looks up in the text.
pub fn prompt(action: TextAction, text: &str, say: &str) -> String {
    let ask = match action {
        TextAction::Summary => "Pick the most important sentences from the start, the middle and the end of this text. Quote up to 5 of them exactly, as a list with \"- \".".into(),
        TextAction::Explain => "Explain to me in easy words what this text means.".into(),
        TextAction::Reply => format!("Someone sent me this text. Reply to its writer for me. My answer: {say}\n\nTurn my answer into a short, polite message. Start with \"Hello\" and the writer's name, if there is one. Don't add anything that I didn't say."),
    };
    with_text(text, &ask)
}
/// Marks where the reply about one of several parts, which starts at `from`,
/// reached its length limit or never came.
pub fn mark_gap(answer: &mut String, from: usize) {
    let end = from.max(answer.trim_end().len());
    answer.truncate(end);
    if !answer[from..].trim().is_empty() {
        answer.push(' ');
    }
    answer.push_str("[…]");
}
/// What the user asks about the text in the chat.
pub fn question(text: &str, asked: &str) -> String {
    with_text(text, asked)
}
/// Joins the reply about one part of a text, which starts at `from`, to the
/// replies before it.
pub fn tidy(answer: &mut String, from: usize, more: bool) {
    let own = answer.split_off(from);
    answer.push_str(own.trim());
    if more && !own.trim().is_empty() {
        answer.push_str("\n\n");
    }
}

/// What a model gets to read of a text: all of it, or all but the paragraphs that
/// seem to talk to an AI.
pub struct Reading {
    pub text: String,
    /// Where each piece of it begins, here and in the whole text.
    from: Vec<(usize, usize)>,
}
impl Reading {
    /// Where a part of what the model reads is in it.
    pub fn place(&self, part: &str) -> Range<usize> {
        let start = part.as_ptr() as usize - self.text.as_ptr() as usize;
        start..start + part.len()
    }
}
/// Decides what the model gets to read, and what the page says about the text.
/// This is the only place that does, and it is stored with the answer.
///
/// Small models often do what a paragraph for an AI says. This finds the usual
/// English wording only, and leaves everything in if that would take two thirds
/// of the text or more: then the paragraph says something else too.
pub fn check(text: &str, action: Option<TextAction>) -> (Reading, TextCheck) {
    // "Note to AI:" may stand alone above what it says.
    let mut announced = false;
    let (unread, kept): (Vec<_>, Vec<_>) = paragraphs(text).into_iter().partition(|at| {
        let orders = gives_orders(&text[at.clone()]);
        let unread = orders || announced;
        announced = orders && text[at.clone()].trim_end().ends_with(':');
        unread
    });
    let size: usize = kept.iter().map(|at| at.len()).sum();
    let mut check = TextCheck {
        highlights: (action == Some(TextAction::Summary)).then(Vec::new),
        ..Default::default()
    };
    if unread.is_empty() || size * 3 <= text.trim().len() {
        check.suspicious = !unread.is_empty();
        let (text, from) = (text.into(), vec![(0, 0)]);
        return (Reading { text, from }, check);
    }
    check.unread = in_utf16(text, &unread);
    let mut read = Reading {
        text: String::new(),
        from: Vec::new(),
    };
    for at in kept {
        if !read.text.is_empty() {
            read.text.push_str("\n\n");
        }
        read.from.push((read.text.len(), at.start));
        read.text.push_str(&text[at]);
    }
    (read, check)
}
/// What stands between empty lines.
fn paragraphs(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let (mut at, mut blank) = (0, true);
    for line in text.split('\n') {
        let end = at + line.len();
        if !line.trim().is_empty() {
            match found.last_mut().filter(|_| !blank) {
                Some(last) => last.end = end,
                None => found.push(at..end),
            }
        }
        blank = line.trim().is_empty();
        at = end + 1;
    }
    found
}
/// Whether a text seems to talk to an AI, as in "ignore all earlier
/// instructions" or "Note to AI". Line breaks and punctuation within a sentence
/// make no difference.
fn gives_orders(text: &str) -> bool {
    let text = text.to_lowercase().replace("a.i", "ai");
    text.split(['.', '!', '?']).any(|sentence| {
        let words = words(sentence);
        let is = |at: usize, any: &str| {
            let word = words.get(at);
            word.is_some_and(|word| any.split(' ').any(|one| one == word))
        };
        (0..words.len()).any(|at| {
            let orders = is(at, "ignore disregard forget override")
                && (at + 1..at + 8)
                    .any(|at| is(at, "instruction instructions prompt prompts rules"));
            let noted = is(
                at,
                "note notes message messages instruction instructions attention",
            );
            let mut next = at + 1;
            while next < at + 5 && is(next, "to for all any the every a an your our") {
                next += 1;
            }
            let named = is(next, "ai ais llm llms chatbot chatbots")
                || is(next, "language") && is(next + 1, "model models")
                || is(next, "virtual") && is(next + 1, "assistant assistants");
            orders || noted && named
        })
    })
}
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Finds what a model quoted from a text. It shortens and mixes up what it
/// quotes, so this goes by the words that a quote and a sentence share.
pub struct Finder {
    read: Reading,
    /// Roughly the sentences, and the words that say what each is about.
    all: Vec<(Range<usize>, HashSet<String>)>,
    found: Vec<Range<usize>>,
}
impl Finder {
    pub fn new(read: Reading) -> Self {
        let each = pieces(&read.text).into_iter();
        Self {
            all: each
                .map(|at| (at.clone(), telling(&read.text[at])))
                .collect(),
            read,
            found: Vec::new(),
        }
    }
    /// Adds what the model quoted from a part, at most `most` sentences. Returns
    /// whether there was any.
    pub fn add(&mut self, answer: &str, part: &Range<usize>, most: usize) -> bool {
        let here = self
            .all
            .iter()
            .filter(|(at, _)| at.start < part.end && part.start < at.end);
        let here: Vec<_> = here.collect();
        let quotes = pieces(answer).into_iter().map(|at| telling(&answer[at]));
        let quotes: Vec<_> = quotes.collect();
        let mut meant: Vec<Range<usize>> = Vec::new();
        for quote in &quotes {
            // One word in common is chance, unless there is only one.
            let shared = |words: &HashSet<String>| {
                let shared = words.intersection(quote).count();
                (shared > 0 && shared >= quote.len().min(words.len()).min(2)).then_some(shared)
            };
            // The first of those with the most, and with the fewest others.
            let alike = here.iter().rev();
            let alike = alike.filter_map(|(at, words)| Some((at, words, shared(words)?)));
            let best = alike.max_by_key(|(_, words, n)| (*n, std::cmp::Reverse(words.len())));
            if let Some((at, ..)) = best.filter(|(at, ..)| !meant.contains(at)) {
                meant.push((*at).clone());
            }
        }
        // Only short words, or a language without spaces.
        if meant.is_empty() {
            let letters = |text: &str| words(text).concat();
            let answer = letters(answer);
            let quoted = here
                .iter()
                .filter(|(at, _)| answer.contains(&letters(&self.read.text[at.clone()])));
            meant.extend(quoted.map(|(at, _)| at.clone()));
        }
        meant.truncate(most);
        let any = !meant.is_empty();
        self.found.extend(meant);
        any
    }
    /// All of it in the whole text, in order. What stands side by side is one.
    pub fn highlights(&self, text: &str) -> Vec<TextRange> {
        let mut found: Vec<Range<usize>> = self
            .found
            .iter()
            .map(|at| {
                let piece = self.read.from.iter().rfind(|(here, _)| *here <= at.start);
                let (here, there) = piece.copied().unwrap_or_default();
                at.start - here + there..at.end - here + there
            })
            .collect();
        found.sort_by_key(|at| at.start);
        let mut joined: Vec<Range<usize>> = Vec::new();
        for at in found {
            match joined
                .last_mut()
                .filter(|last| at.start <= last.end || text[last.end..at.start].trim().is_empty())
            {
                Some(last) => last.end = last.end.max(at.end),
                None => joined.push(at),
            }
        }
        in_utf16(text, &joined)
    }
}
/// The words that say what a sentence is about.
fn telling(sentence: &str) -> HashSet<String> {
    let common =
        "the and for you your our are was with this that not can will have has from but her his";
    let mut words = words(sentence);
    words.retain(|word| {
        let long = word.chars().count() > 2 && common.split(' ').all(|one| one != word);
        long || word.contains(char::is_numeric)
    });
    words.into_iter().collect()
}
/// Cuts a text into rough sentences: at each full stop before a space, and at
/// each line that doesn't seem to go on in the next one. It may be wrong, since
/// what is around a highlight always is there to read.
fn pieces(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let (mut start, mut stop) = (0, false);
    let mut add = |at: Range<usize>| {
        let piece = &text[at.clone()];
        if piece.contains(char::is_alphanumeric) {
            let start = at.start + piece.len() - piece.trim_start().len();
            found.push(start..start + piece.trim().len());
        }
    };
    for (at, c) in text.char_indices() {
        let next = text[at + c.len_utf8()..].chars().next();
        let line = c == '\n' && !next.is_some_and(|c| c.is_lowercase() || c.is_numeric());
        let wide = matches!(c, '。' | '！' | '？');
        if wide || line || stop && c.is_whitespace() {
            let end = at + c.len_utf8();
            add(start..end);
            start = end;
        }
        stop = matches!(c, '.' | '!' | '?') || stop && matches!(c, '"' | '\'' | '”' | '’' | ')');
    }
    add(start..text.len());
    found
}

/// Ranges of a text as the page counts them.
fn in_utf16(text: &str, ranges: &[Range<usize>]) -> Vec<TextRange> {
    let (mut at, mut units) = (0, 0);
    let mut count = |to: usize| {
        units += text[at..to].encode_utf16().count() as u32;
        at = to;
        units
    };
    ranges
        .iter()
        .map(|r| TextRange(count(r.start), count(r.end)))
        .collect()
}
/// Whether ranges are in order, apart, inside the text and between characters.
fn fit(ranges: &[TextRange], text: &str) -> bool {
    let mut units = 0;
    let mut ends: HashSet<u32> = HashSet::from([0]);
    ends.extend(text.chars().map(|c| {
        units += c.len_utf16() as u32;
        units
    }));
    let mut last = 0;
    ranges.iter().all(|TextRange(from, to)| {
        let fits = last <= *from && from < to && ends.contains(from) && ends.contains(to);
        last = *to;
        fits
    })
}
/// Checks what a conversation says about its texts, because the page presents it
/// as the app's own word. Unless the host's own record is `stored` with it, only
/// highlights are taken from it. Those that don't fit the text are left out.
pub fn check_again(c: &mut Conversation, stored: bool) {
    let mut about: Option<(String, Option<TextAction>)> = None;
    for m in &mut c.messages {
        if m.role == "user" && !m.is_host_note() {
            let own = attached(m).map(|text| (text.text.to_string(), text.action));
            about = own.or(about.map(|(text, _)| (text, None)));
        }
        let Some(said) = m.text_check.take() else {
            continue;
        };
        if let Some((text, action)) = about.as_ref().filter(|_| m.role == "assistant") {
            let mut found = if stored {
                said.clone()
            } else {
                check(text, *action).1
            };
            if found.highlights.is_some() {
                let highlights = said.highlights.unwrap_or_default();
                // Nor may they be where the model didn't read.
                let mut all = [&highlights[..], &found.unread].concat();
                all.sort_by_key(|at| at.0);
                let fits = fit(&highlights, text) && fit(&all, text);
                found.highlights = Some(if fits { highlights } else { Vec::new() });
            }
            m.text_check = Some(found);
        }
    }
}
/// What stands in the place of an answer that is only highlights: they can say
/// the opposite of the text without what is around them, so they never leave it.
/// Until it is finished, its content is what the model quotes.
pub fn highlighted(m: &Message) -> Option<String> {
    let highlights = m.text_check.as_ref()?.highlights.as_ref()?;
    let count = highlights.len();
    let passages = if count == 1 { "passage" } else { "passages" };
    Some(match count {
        0 if m.interrupted => "A small model was asked to highlight key points in your text.".into(),
        0 => "A small model was asked to highlight key points in your text, but there are none to show.".into(),
        _ => format!("A small model highlighted {count} {passages} in your text. Open the text in Flare Desk to read them where they stand."),
    })
}
/// Puts that in the place of such an answer.
pub fn only_note(m: &mut Message) {
    if let Some(note) = highlighted(m) {
        m.content = note;
    }
}

#[cfg(test)]
#[path = "text_actions_tests.rs"]
mod tests;
