//! Things the user can do with a text they already have, such as an email or a
//! letter: summarise it, explain it or draft a reply.
//!
//! The text is attached to the user's message (`context` with the kind `text`).
//! Somebody else may have written it, so it is treated like mail: the model
//! gets no tools and nothing of the conversation beside it, and a conversation
//! with such a text never gets a folder. A text that doesn't fit the model's
//! context is read in parts, or the answer says how much of it was used.
use crate::{contract::*, tools::estimate_tokens};
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashSet},
};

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
/// tests/fixtures/text-actions-v1.json: see docs/quality-gates.md. A summary is
/// quotes, which `quoted` then takes from the text itself.
pub fn prompt(action: TextAction, text: &str, say: &str) -> String {
    let ask = match action {
        TextAction::Summary => "Pick the most important sentences from the start, the middle and the end of this text. Quote up to 5 of them exactly, as a list with \"- \".".into(),
        TextAction::Explain => "Explain to me in easy words what this text means.".into(),
        TextAction::Reply => format!("Someone sent me this text. Reply to its writer for me. My answer: {say}\n\nTurn my answer into a short, polite message. Start with \"Hello\" and the writer's name, if there is one. Don't add anything that I didn't say."),
    };
    with_text(text, &ask)
}
/// The sentences of a text, in order. A line that ends without a full stop, such
/// as a heading or an item of a list, counts as one, unless the sentence seems
/// to go on in the next line, as on scanned paper.
pub fn sentences(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let long = |line: &str| line.trim().chars().count();
    let widest = lines.iter().map(|line| long(line)).max().unwrap_or(0);
    let goes_on = |line: &str, next: &str| {
        let (line, next) = (line.trim(), next.trim());
        let number = next.trim_start_matches(|c: char| c.is_ascii_digit());
        let item = next.starts_with(['-', '*', '•', '–'])
            || number.len() < next.len() && (number.starts_with(". ") || number.starts_with(") "));
        let full = long(line) >= 25 && long(line) * 4 >= widest * 3;
        !line.is_empty()
            && !line.ends_with(['.', '!', '?', ':'])
            && !next.is_empty()
            && !item
            && (next.starts_with(char::is_lowercase) || full)
    };
    let mut found = Vec::new();
    // Where the current run of lines starts, and where this line does.
    let (mut from, mut at) = (0, 0);
    for (n, line) in lines.iter().enumerate() {
        let end = at + line.len();
        if !lines.get(n + 1).is_some_and(|next| goes_on(line, next)) {
            split_sentences(&text[from..end], &mut found);
            from = (end + 1).min(text.len());
        }
        at = end + 1;
    }
    found.retain(|s| s.contains(char::is_alphanumeric));
    found.into_iter().map(str::trim).collect()
}
fn split_sentences<'a>(run: &'a str, found: &mut Vec<&'a str>) {
    let mut start = 0;
    for (at, mark) in run.char_indices() {
        if at < start || !matches!(mark, '.' | '!' | '?') {
            continue;
        }
        let after = &run[at + 1..];
        let rest = after.trim_start_matches(['"', '\'', '”', '’', ')', ']']);
        let end = run.len() - rest.len();
        let next = rest.trim_start().chars().next();
        let new = rest.starts_with(char::is_whitespace) && next.is_some_and(|c| !c.is_lowercase());
        if new && !(mark == '.' && shortened(&run[start..at], next)) {
            found.push(&run[start..end]);
            start = end;
        }
    }
    found.push(&run[start..]);
}
/// Whether the full stop after `before` belongs to a short form such as "Mr."
/// or "J.", or to a number within a sentence.
fn shortened(before: &str, next: Option<char>) -> bool {
    let word = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    let short = [
        "mr", "mrs", "ms", "dr", "prof", "st", "no", "nr", "approx", "ca", "e.g", "i.e", "vs",
    ];
    word.chars().count() == 1 && word.chars().all(char::is_alphanumeric)
        || short.contains(&word.to_lowercase().as_str())
        || word.chars().all(|c| c.is_ascii_digit()) && !next.is_some_and(char::is_uppercase)
}

/// The words of a sentence, for comparing it with another.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}
/// Words that any two sentences may share.
const COMMON: [&str; 20] = [
    "the", "and", "for", "you", "your", "our", "are", "was", "with", "this", "that", "not", "can",
    "will", "have", "has", "from", "but", "her", "his",
];
/// Puts the sentences of the text in the place of what a model wrote when it was
/// asked to quote them. A small model shortens and mixes up what it quotes, so
/// only which sentences it meant counts, and every word comes from the text.
/// Empty if it quoted nothing that is there.
pub fn quoted(answer: &str, text: &str) -> String {
    // The words that say what a sentence is about.
    let telling = |sentence: &str| -> HashSet<String> {
        let mut words = words(sentence);
        words.retain(|w| {
            let long = w.chars().count() > 2 && !COMMON.contains(&w.as_str());
            long || w.contains(char::is_numeric)
        });
        words.into_iter().collect()
    };
    let all = sentences(text);
    let known: Vec<_> = all.iter().map(|sentence| telling(sentence)).collect();
    // One word in common is chance, or a heading or greeting that says nothing
    // alone. In a text of a few words it is all there is.
    let quotes: Vec<_> = sentences(answer).into_iter().map(telling).collect();
    let mut picked = pick(&quotes, &known, 2);
    if picked.is_empty() {
        picked = pick(&quotes, &known, 1);
    }
    let line = |at: &usize| {
        let sentence = all[*at].trim_start_matches(['-', '*', '•', ' ']);
        let words: Vec<&str> = sentence.split_whitespace().collect();
        format!("- {}", words.join(" "))
    };
    picked.iter().map(line).collect::<Vec<_>>().join("\n")
}
/// The sentence that each quote shares the most words with, if at least `least`.
fn pick(quotes: &[HashSet<String>], known: &[HashSet<String>], least: usize) -> BTreeSet<usize> {
    let mut picked = BTreeSet::new();
    for quote in quotes {
        let best = known.iter().enumerate().map(|(at, sentence)| {
            let shared = sentence.intersection(quote).count();
            // The most words in common, then the fewest besides, then the first.
            (shared, Reverse(sentence.len()), Reverse(at))
        });
        if let Some((shared, _, Reverse(at))) = best.max() {
            if shared >= least {
                picked.insert(at);
            }
        }
    }
    picked
}
/// The text without the paragraphs that seem to talk to an AI, and whether
/// there were any. Small models often do what such a paragraph says. It finds
/// the usual English wording only, as `speaksToAi` in src/text-actions.ts does,
/// and leaves everything in if that would take two thirds of the text or more: then
/// the paragraph says something else too. The page warns in both cases.
pub fn without_orders(text: &str) -> (String, bool) {
    let all: Vec<&str> = text.split("\n\n").collect();
    let kept: Vec<&str> = all.iter().copied().filter(|p| !speaks_to_ai(p)).collect();
    let kept = kept.join("\n\n");
    if kept.trim().len() * 3 <= text.trim().len() {
        return (text.into(), false);
    }
    let left_out = kept.len() < text.len();
    (kept, left_out)
}
fn speaks_to_ai(text: &str) -> bool {
    text.split(['.', '!', '?', '\n']).any(|sentence| {
        let words = words(sentence);
        let is = |at: usize, any: &[&str]| words.get(at).is_some_and(|w| any.contains(&w.as_str()));
        (0..words.len()).any(|at| {
            let orders = is(at, &["ignore", "disregard", "forget", "override"])
                && (at + 1..at + 8).any(|next| {
                    is(
                        next,
                        &["instruction", "instructions", "prompt", "prompts", "rules"],
                    )
                });
            let mut next = at + 1;
            next += usize::from(is(next, &["to", "for"]));
            next += usize::from(is(next, &["all", "any", "the"]));
            let named = is(next, &["ai", "llm", "llms", "chatbot", "chatbots"])
                || is(next, &["language"]) && is(next + 1, &["model", "models"])
                || is(next, &["virtual"]) && is(next + 1, &["assistant", "assistants"]);
            let noted = is(
                at,
                &[
                    "note",
                    "notes",
                    "message",
                    "messages",
                    "instruction",
                    "instructions",
                    "attention",
                ],
            );
            orders || noted && named
        })
    })
}

/// Marks where the reply about one of several parts, which starts at `from`,
/// reached its length limit or never came.
pub fn mark_gap(action: Option<TextAction>, answer: &mut String, from: usize) {
    let end = from.max(answer.trim_end().len());
    answer.truncate(end);
    if !answer[from..].trim().is_empty() {
        answer.push(' ');
    } else if action == Some(TextAction::Summary) {
        answer.push_str("- ");
    }
    answer.push_str("[…]");
}
/// What the user asks about the text in the chat.
pub fn question(text: &str, asked: &str) -> String {
    with_text(text, asked)
}
/// Joins the reply about one part of a text, which starts at `from`, to the
/// replies before it: bullet points go on as one list.
pub fn tidy(action: TextAction, answer: &mut String, from: usize, more: bool) {
    let own = answer.split_off(from);
    answer.push_str(own.trim());
    if more && !own.trim().is_empty() {
        answer.push_str(if action == TextAction::Summary {
            "\n"
        } else {
            "\n\n"
        });
    }
}

#[cfg(test)]
#[path = "text_actions_tests.rs"]
mod tests;
