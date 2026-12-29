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
    ops::Range,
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
/// Where a part of a text is in it.
pub fn place(part: &str, text: &str) -> Range<usize> {
    let start = part.as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.len()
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
    // A line may end within a sentence, and the rest can then say the opposite.
    let sentence = || {
        let ends = spans(text).into_iter().map(|at| at.end);
        ends.take_while(|end| *end <= fits)
            .filter(|end| *end >= fits / 2)
            .last()
    };
    let end = after("\n\n")
        .or_else(sentence)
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
/// quotes, which `Sentences` then takes from the text itself.
pub fn prompt(action: TextAction, text: &str, say: &str) -> String {
    let ask = match action {
        TextAction::Summary => "Pick the most important sentences from the start, the middle and the end of this text. Quote up to 5 of them exactly, as a list with \"- \".".into(),
        TextAction::Explain => "Explain to me in easy words what this text means.".into(),
        TextAction::Reply => format!("Someone sent me this text. Reply to its writer for me. My answer: {say}\n\nTurn my answer into a short, polite message. Start with \"Hello\" and the writer's name, if there is one. Don't add anything that I didn't say."),
    };
    with_text(text, &ask)
}
/// The sentences of a text, in order, and the lines that introduce some of them.
struct Reading {
    sentences: Vec<Sentence>,
    /// Each in one line. One within a list has what introduces that list before it.
    openings: Vec<String>,
}
struct Sentence {
    at: Range<usize>,
    /// The line that introduces the list or paragraph that it is in, such as
    /// "You do not need to:". Alone it can say the opposite, so it is never
    /// shown without that.
    under: Option<usize>,
}
impl Reading {
    fn opening(&self, sentence: &Sentence) -> Option<&str> {
        sentence.under.map(|under| self.openings[under].as_str())
    }
}
/// What a list stands under.
struct Scope {
    opening: usize,
    /// None for paragraphs.
    items: Option<Level>,
    /// If an item of another list introduces this one.
    by: Option<Level>,
}
/// The mark of an item and how far it is indented.
type Level = (char, usize);

/// Where the sentences of a text are, in order.
fn spans(text: &str) -> Vec<Range<usize>> {
    let sentences = reading(text).sentences.into_iter();
    sentences.map(|sentence| sentence.at).collect()
}
/// Finds the sentences of a text, and what introduces them.
///
/// Half a sentence can say the opposite of the whole one, and too long a quote
/// does no harm. So lines, and what stands on both sides of a full stop, stay
/// together unless it is clear that something new begins.
fn reading(text: &str) -> Reading {
    let mut lines: Vec<Line> = Vec::new();
    let (mut at, mut blank) = (0, true);
    for line in text.split('\n') {
        if line.trim().is_empty() {
            blank = true;
        } else {
            lines.push(Line {
                at: at..at + line.len(),
                text: line.trim(),
                indent: line.len() - line.trim_start().len(),
                after_blank: std::mem::take(&mut blank),
            });
        }
        at += line.len() + 1;
    }
    let mut found = Reading {
        sentences: Vec::new(),
        openings: Vec::new(),
    };
    let mut scopes: Vec<Scope> = Vec::new();
    let mut before: Option<&[Line]> = None;
    for run in runs(&lines) {
        let run = &lines[run];
        set_scope(text, before, run, &mut scopes, &mut found);
        read_run(text, run, scopes.last().map(|s| s.opening), &mut found);
        before = Some(run);
    }
    found
}
/// The lines that belong together.
fn runs(lines: &[Line]) -> Vec<Range<usize>> {
    const FOOTER_WORDS: usize = 8;
    let capital = |line: &Line| mark_of(line.text).is_some_and(|(_, rest)| starts_new(rest));
    let list = lines.iter().filter(|line| capital(line)).count() > 1;
    let mut runs: Vec<Range<usize>> = Vec::new();
    // The marks of the lists that go on, and the next number of each.
    let mut marks: HashSet<char> = HashSet::new();
    let mut numbers: HashSet<u32> = HashSet::new();
    for (n, line) in lines.iter().enumerate() {
        let mark = mark_of(line.text).map(|(mark, _)| mark);
        let number = number_of(line.text);
        let clear_item = list && capital(line)
            || mark.is_some_and(|mark| marks.contains(&mark))
            || number.is_some_and(|number| numbers.contains(&number));
        let run = runs.last_mut();
        let Some(run) = run.filter(|_| n > 0 && !is_break(&lines[n - 1], line, clear_item)) else {
            runs.push(n..n + 1);
            if level(line).is_none() {
                marks.clear();
                numbers.clear();
            }
            marks.extend(mark);
            numbers.extend(number.and_then(|number| number.checked_add(1)));
            continue;
        };
        run.end = n + 1;
        // What goes on after an empty line may have begun before the foot of a
        // page, such as "Page 2 of 5".
        let mut footer = line.after_blank.then_some(n);
        while let (Some(end), [.., last, foot]) = (footer, &runs[..]) {
            let (last, foot) = (last.clone(), foot.clone());
            let ended = &lines[last.end - 1];
            let goes_on = !ends_sentence(ended.text)
                && !announces(ended.text)
                && !is_greeting(ended.text)
                && level(&lines[foot.start]).is_none();
            let size = |lines: &[Line]| lines.iter().map(|l| words(l.text).len()).sum::<usize>();
            if !goes_on || size(&lines[foot.start..end]) > FOOTER_WORDS {
                break;
            }
            runs.pop();
            runs.last_mut().expect("there are two").end = foot.end;
            footer = Some(last.end);
        }
    }
    runs
}
/// Works out what the next lines stand under. Items stand under the line before
/// their list, and a paragraph under a line with a colon. A line may be shown
/// under one too many, but not under one too few.
fn set_scope(
    text: &str,
    before: Option<&[Line]>,
    run: &[Line],
    scopes: &mut Vec<Scope>,
    found: &mut Reading,
) {
    let Some(before) = before else {
        return;
    };
    let last = &before[before.len() - 1];
    let ended = ends_sentence(last.text);
    let by = level(&before[0]);
    let mut opens = announces(last.text);
    let mut end = last.at.end;
    let items = level(&run[0]);
    if let Some(items) = items {
        let same = scopes.iter().rposition(|scope| scope.items == Some(items));
        opens |= match by {
            None => !ended || last.text.trim_end_matches(CLOSERS).ends_with(['?', '？']),
            Some(by) => items.1 > by.1 || !ended && items.0 != by.0 && same.is_none(),
        };
        // The first items may have gone on from the line before them, when it
        // wasn't clear that they are some.
        let joined = |line: &Line| level(line).is_some_and(|(mark, _)| mark == items.0);
        if let Some(first) = before.iter().skip(1).position(joined) {
            opens = true;
            end = before[first].at.end;
        }
        if let Some(same) = same.filter(|_| !opens) {
            scopes.truncate(same + 1);
        }
    } else if !opens {
        // "Heating costs", "Water costs" and so on, each on its own.
        let more = !ended && !ends_sentence(run[run.len() - 1].text);
        // The first may have gone on from the line with the colon.
        let colon = |line: &Line| announces(line.text) && !is_greeting(line.text);
        if let Some(colon) = before.iter().rposition(colon).filter(|_| more) {
            opens = true;
            end = before[colon].at.end;
        } else if !more || scopes.last().is_some_and(|scope| scope.items.is_some()) {
            scopes.clear();
        }
    }
    if opens && !is_greeting(last.text) {
        let mut all = found.sentences.iter().rev();
        let Some(sentence) = all.find(|sentence| sentence.at.start < end) else {
            return;
        };
        let (from, under) = (sentence.at.start, sentence.under);
        let end = end.min(sentence.at.end);
        let opening = add_opening(found, &text[from..end], under);
        if by.is_none() || items.is_none() {
            scopes.clear();
        }
        scopes.push(Scope { opening, items, by });
    }
    // In "- Not covered:", "- water", "- Covered:" the last is no part of the
    // first.
    let next = announces(run[run.len() - 1].text);
    if next && items.is_some() {
        while scopes
            .last()
            .is_some_and(|scope| scope.items == items && scope.by == items)
        {
            scopes.pop();
        }
    }
}
fn add_opening(found: &mut Reading, line: &str, under: Option<usize>) -> usize {
    let line = shown_as(line);
    let whole = match under {
        Some(under) => format!("{} {line}", found.openings[under]),
        None => line,
    };
    found.openings.push(whole);
    found.openings.len() - 1
}
/// Adds the sentences of lines that belong together.
fn read_run(text: &str, run: &[Line], under: Option<usize>, found: &mut Reading) {
    let mut all = Vec::new();
    split_sentences(text, run[0].at.start..run[run.len() - 1].at.end, &mut all);
    let mut colons = run[..run.len() - 1]
        .iter()
        .filter(|line| announces(line.text) && !is_greeting(line.text))
        .map(|line| line.at.end)
        .peekable();
    let mut inner = under;
    for at in all {
        let sentence = &text[at.clone()];
        let start = at.start + sentence.len() - sentence.trim_start().len();
        let at = start..start + sentence.trim().len();
        if text[at.clone()].contains(char::is_alphanumeric) {
            let under = inner;
            found.sentences.push(Sentence {
                at: at.clone(),
                under,
            });
        }
        // What follows a line with a colon in the same paragraph.
        let mut colon = None;
        while let Some(end) = colons.next_if(|end| *end <= at.end) {
            colon = Some(end);
        }
        if let Some(end) = colon.filter(|end| *end > at.start) {
            inner = Some(add_opening(found, &text[at.start..end], under));
        }
    }
}
struct Line<'a> {
    at: Range<usize>,
    text: &'a str,
    indent: usize,
    /// The first line, or one after an empty line.
    after_blank: bool,
}
/// Whether something new clearly begins with `next`, after the line `last`.
fn is_break(last: &Line, next: &Line, clear_item: bool) -> bool {
    let ended = ends_sentence(last.text);
    let announces = announces(last.text);
    if next.text.starts_with(BULLETS) {
        return true;
    }
    let unfinished = !ended && ends_open(last.text);
    // A dash or a number can also stand within a sentence.
    if mark_of(next.text).is_some() || number_of(next.text).is_some() {
        return ended || announces || clear_item || next.after_blank && !unfinished;
    }
    if last.after_blank && is_greeting(last.text) {
        return true;
    }
    // Between other lines, only the full stop at the end counts, and that is up
    // to `split_sentences`.
    next.after_blank && (ended || !unfinished && (announces || starts_new(next.text)))
}
fn announces(line: &str) -> bool {
    line.ends_with([':', '：'])
}
/// Marks that only items of a list have.
const BULLETS: [char; 5] = ['•', '·', '▪', '◦', '●'];
/// How a line is marked as an item of a list, if it is.
fn level(line: &Line) -> Option<Level> {
    let bullet = line.text.chars().next().filter(|c| BULLETS.contains(c));
    let mark = bullet
        .or_else(|| mark_of(line.text).map(|(mark, _)| mark))
        .or_else(|| number_of(line.text).map(|_| '1'))?;
    Some((mark, line.indent))
}
/// The mark of a list item that could also be a dash, and what follows it.
fn mark_of(line: &str) -> Option<(char, &str)> {
    let rest = line.strip_prefix(['-', '*', '–', '—'])?;
    let mark = line.chars().next()?;
    rest.starts_with(char::is_whitespace)
        .then(|| (mark, rest.trim_start()))
}
/// The number of a list item such as "2. Towel" or "2) Towel".
fn number_of(line: &str) -> Option<u32> {
    let end = line.find(|c: char| !c.is_ascii_digit())?;
    let rest = line[end..].strip_prefix(['.', ')'])?;
    let item = rest.starts_with(char::is_whitespace);
    line[..end].parse().ok().filter(|_| item)
}
/// A letter that isn't small, or what comes before a quoted or bracketed
/// sentence. A number or a sign such as "€" may belong to what is before it.
fn starts_new(text: &str) -> bool {
    text.starts_with(|c: char| {
        c.is_alphabetic() && !c.is_lowercase()
            || matches!(c, '"' | '“' | '„' | '«' | '(' | '[' | '「')
    })
}
fn is_greeting(line: &str) -> bool {
    let words = words(line);
    let greets = ["dear", "hello", "hi", "hey"];
    words.first().is_some_and(|w| greets.contains(&w.as_str()))
        && words.len() <= 6
        && line.ends_with([',', '!', ':'])
        && line.matches(',').count() < 2
        && !words
            .iter()
            .any(|w| ["you", "we", "i", "not", "no", "never"].contains(&w.as_str()))
}
/// What may close a quote or a bracket right after the end of a sentence.
const CLOSERS: [char; 9] = ['"', '\'', '”', '’', '“', '»', ')', ']', '」'];
fn ends_sentence(line: &str) -> bool {
    let line = line.trim_end_matches(CLOSERS);
    match line.strip_suffix('.') {
        Some(before) => !shortened(before),
        None => line.ends_with(['!', '?', '。', '！', '？']),
    }
}
/// Whether a line stops at a word that no heading ends with.
fn ends_open(line: &str) -> bool {
    let open = [
        "a", "an", "the", "to", "of", "for", "from", "with", "by", "at", "in", "on", "and", "or",
        "but", "not", "no", "never", "nor", "if", "that", "than", "as", "be", "is", "are", "was",
        "were", "have", "has", "had", "do", "does", "did", "must", "may", "can", "cannot", "will",
        "would", "should", "could", "your", "our", "my", "his", "her", "their", "its", "this",
        "these", "until", "pay", "owe",
    ];
    let greets = is_greeting(line);
    let last = line.rsplit(char::is_whitespace).next().unwrap_or("");
    !greets && line.ends_with([',', ';', '-', '–', '—', '.'])
        || open.contains(&last.to_lowercase().as_str())
        || last.to_lowercase().ends_with("n't")
        || last.to_lowercase().ends_with("n’t")
}
fn split_sentences(text: &str, run: Range<usize>, found: &mut Vec<Range<usize>>) {
    let mut start = run.start;
    // What is open where the sentence is read: brackets and quotes.
    let mut open = Open::default();
    // Whether the sentence as a whole stands in them.
    let mut inside = false;
    let mut begun = false;
    let mut chars = text[run.clone()].char_indices().peekable();
    while let Some((at, mark)) = chars.next() {
        let at = run.start + at;
        if !begun && !mark.is_whitespace() {
            begun = true;
            inside = open.after(mark).any() && !open.any();
        }
        let before = open;
        open = open.after(mark);
        // Chinese and Japanese have no space after a sentence.
        let wide = matches!(mark, '。' | '！' | '？');
        if !wide && !matches!(mark, '.' | '!' | '?') {
            continue;
        }
        let mut end = at + mark.len_utf8();
        while let Some((_, c)) = chars.next_if(|(_, c)| CLOSERS.contains(c)) {
            open = open.after(c);
            end += c.len_utf8();
        }
        let rest = &text[end..run.end];
        if !wide && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let next = rest.trim_start();
        let new = match mark {
            '.' => starts_new(next) && !shortened(&text[start..at]),
            _ => !next.starts_with(char::is_lowercase),
        };
        // One that ends within a longer one, as in: The words "Pay now!" are fake.
        let whole = !open.any() && (!before.any() || inside);
        if new && whole {
            found.push(start..end);
            start = end;
            begun = false;
        }
    }
    found.push(start..run.end);
}
#[derive(Clone, Copy, Default)]
struct Open {
    brackets: usize,
    quote: bool,
}
impl Open {
    fn after(mut self, c: char) -> Self {
        match c {
            '(' | '[' | '「' => self.brackets += 1,
            ')' | ']' | '」' => self.brackets = self.brackets.saturating_sub(1),
            // The second closes a quote in German, and opens one in English.
            '"' | '“' => self.quote = !self.quote,
            '„' | '«' => self.quote = true,
            '”' | '»' => self.quote = false,
            _ => {}
        }
        self
    }
    fn any(self) -> bool {
        self.brackets > 0 || self.quote
    }
}
/// A sentence as it is shown: in one line, without the mark of a list.
fn shown_as(sentence: &str) -> String {
    let item = sentence.strip_prefix(['-', '*', '–', '—']);
    // Not the minus of a number.
    let item = item.filter(|rest| rest.starts_with(char::is_whitespace));
    let sentence = item.or(sentence.strip_prefix(BULLETS)).unwrap_or(sentence);
    sentence.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Words that are often cut short with a full stop. Some also end sentences; two
/// of those then stay together.
const SHORT: [&str; 86] = [
    "mr", "mrs", "ms", "dr", "prof", "st", "jr", "sr", "hon", "rev", "gen", "capt", "col", "sgt",
    "lt", "no", "nos", "nr", "approx", "ca", "cca", "cf", "eg", "ie", "etc", "vs", "viz", "resp",
    "incl", "excl", "inc", "ltd", "co", "corp", "llc", "plc", "gmbh", "bros", "assoc", "dept",
    "est", "ext", "fig", "vol", "ed", "art", "para", "sec", "sect", "ch", "pp", "tel", "fax",
    "ave", "rd", "apt", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct",
    "nov", "dec", "mon", "tue", "tues", "wed", "thu", "thur", "thurs", "fri", "sat", "sun", "min",
    "max", "hr", "hrs", "mins", "abs", "bzw", "inkl",
];
/// Whether the full stop after `before` may belong to a short form such as
/// "Mr.", "J." or "a.m.", to a day as in "15. May", or to "...".
fn shortened(before: &str) -> bool {
    let word = before
        .trim_end_matches(CLOSERS)
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '“' | '„' | '/'))
        .next()
        .unwrap_or("")
        .to_lowercase();
    let letters = |piece: &str| piece.chars().count();
    let vowel = |c: char| "aeiouy".contains(c) || !c.is_ascii();
    word.is_empty()
        || word.ends_with('.')
        || word.split('.').all(|piece| letters(piece) <= 2) && word.contains('.')
        || letters(&word) == 1
        || word.len() <= 2 && word.chars().all(|c| c.is_ascii_digit())
        || word.chars().all(char::is_alphabetic) && !word.contains(vowel)
        || SHORT.contains(&word.as_str())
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
/// Begins a sentence below the line that introduces it.
const UNDER: &str = "  - ";
/// The sentences of a whole text, for a summary that is made of them.
pub struct Sentences {
    text: String,
    all: Reading,
    /// The words that say what each is about.
    telling: Vec<HashSet<String>>,
    picked: HashSet<(Option<usize>, String)>,
}
impl Sentences {
    pub fn new(text: &str) -> Self {
        let all = reading(text);
        let each = all.sentences.iter();
        Self {
            telling: each.map(|s| telling(&text[s.at.clone()])).collect(),
            all,
            text: text.into(),
            picked: HashSet::new(),
        }
    }
    /// The sentences that a model meant when it was asked to quote some of a
    /// part of the text, as lines of a list, and whether there were any. One
    /// that an earlier part gave isn't repeated.
    ///
    /// A small model shortens and mixes up what it quotes, so only which
    /// sentences it meant counts, and every word comes from the text. A part may
    /// start or end within a sentence, and half of one can say the opposite, so
    /// it always is the whole one, below the line that introduces it.
    pub fn quoted(&mut self, answer: &str, part: &Range<usize>) -> (String, bool) {
        let answer = answer.replace("\r\n", "\n").replace('\r', "\n");
        let all = &self.all.sentences;
        let here: Vec<usize> = (0..all.len())
            .filter(|n| all[*n].at.start < part.end && part.start < all[*n].at.end)
            .collect();
        // These only say which sentences are meant, so here it does no harm to cut
        // one in half, and the model often puts several between quotation marks.
        let quotes: Vec<_> = answer.lines().flat_map(pieces).map(telling).collect();
        // One word in common is chance, or a heading or greeting that says
        // nothing alone. In a text of a few words it is all there is, and one
        // with only short words has to be quoted exactly.
        let mut meant = self.meant(&quotes, &here, 2);
        if meant.is_empty() {
            meant = self.meant(&quotes, &here, 1);
        }
        if meant.is_empty() {
            let letters = |text: &str| words(text).concat();
            let answer = letters(&answer);
            meant.extend(here.iter().copied().filter(|n| {
                let sentence = letters(&self.text[all[*n].at.clone()]);
                !sentence.is_empty() && answer.contains(&sentence)
            }));
        }
        let found = !meant.is_empty();
        let mut lines: Vec<String> = Vec::new();
        // The line without a mark that the last one stands under, or is.
        let mut top: Option<String> = None;
        for n in meant {
            let sentence = &self.all.sentences[n];
            let shown = shown_as(&self.text[sentence.at.clone()]);
            if !self.picked.insert((sentence.under, shown.clone())) {
                continue;
            }
            let Some(opening) = self.all.opening(sentence) else {
                lines.push(format!("- {shown}"));
                top = Some(shown);
                continue;
            };
            if top.as_deref() != Some(opening) {
                lines.push(format!("- {opening}"));
                top = Some(opening.into());
            }
            lines.push(format!("{UNDER}{shown}"));
        }
        (lines.join("\n"), found)
    }
    /// The sentence that each quote shares the most words with, if at least
    /// `least`.
    fn meant(&self, quotes: &[HashSet<String>], here: &[usize], least: usize) -> BTreeSet<usize> {
        let mut meant = BTreeSet::new();
        for quote in quotes {
            let best = here.iter().map(|n| {
                let shared = self.telling[*n].intersection(quote).count();
                // The most words in common, then the fewest besides, then the first.
                (shared, Reverse(self.telling[*n].len()), Reverse(*n))
            });
            if let Some((shared, _, Reverse(n))) = best.max() {
                if shared >= least {
                    meant.insert(n);
                }
            }
        }
        meant
    }
}
/// A line cut at every full stop that has a space after it.
fn pieces(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut stop = false;
    for (at, c) in line.char_indices() {
        if stop && c.is_whitespace() {
            found.push(&line[start..at]);
            start = at;
        }
        stop = matches!(c, '.' | '!' | '?') || stop && CLOSERS.contains(&c);
        if matches!(c, '。' | '！' | '？') {
            found.push(&line[start..at + c.len_utf8()]);
            start = at + c.len_utf8();
        }
    }
    found.push(&line[start..]);
    found
}
fn telling(sentence: &str) -> HashSet<String> {
    let mut words = words(sentence);
    words.retain(|w| {
        let long = w.chars().count() > 2 && !COMMON.contains(&w.as_str());
        long || w.contains(char::is_numeric)
    });
    words.into_iter().collect()
}

/// What a model gets to read of a text, and what the page says about it. This is
/// the only place that decides it, and it is stored with the answer.
pub fn check(text: &str, action: Option<TextAction>) -> (String, TextCheck) {
    let (read, left_out) = without_orders(text);
    let facts = match action {
        Some(TextAction::Summary | TextAction::Explain) => facts(&read),
        _ => Vec::new(),
    };
    let check = TextCheck {
        quotes: action == Some(TextAction::Summary),
        exact: false,
        left_out,
        // One at a time, so that harmless words don't add up to an order.
        suspicious: paragraphs(&read).iter().any(|text| gives_orders(text)),
        facts,
    };
    (read, check)
}
/// Whether an answer is a list of whole sentences of the text and nothing else,
/// but marks for gaps. One that a line of the text introduces has to stand below
/// that line.
pub fn is_exact(answer: &str, text: &str) -> bool {
    let all = reading(text);
    let each = all.sentences.iter();
    let real: HashSet<(Option<&str>, String)> = each
        .map(|s| (all.opening(s), shown_as(&text[s.at.clone()])))
        .collect();
    let mut top = None;
    // An opening may only be there for what is below it.
    let mut waits = false;
    let mut any = false;
    for line in answer.lines() {
        if let Some(line) = line.strip_prefix(UNDER) {
            if top.is_none() || !real.contains(&(top, line.to_string())) {
                return false;
            }
            waits = false;
        } else if let Some(line) = line.strip_prefix("- ").filter(|_| !waits) {
            top = Some(line).filter(|line| *line != GAP);
            waits = top.is_some() && !real.contains(&(None, line.to_string()));
        } else {
            return false;
        }
        any |= top.is_some();
    }
    any && !waits
}
/// Finds out again what a conversation from an import or from the page says about
/// its texts: the page presents it as the app's own word. For a text that is
/// `known`, by the ID of its message, the record stays, except whether the answer
/// is exact.
pub fn check_again(c: &mut Conversation, known: impl Fn(&str, &str) -> bool) {
    let mut about: Option<(String, Option<TextAction>, bool)> = None;
    for m in &mut c.messages {
        if m.role == "user" && !m.is_host_note() {
            let own = attached(m)
                .map(|text| (text.text.to_string(), text.action, known(&m.id, text.text)));
            about = own.or(about.map(|(text, _, known)| (text, None, known)));
        }
        let Some(said) = m.text_check.take() else {
            continue;
        };
        let Some((text, action, known)) = about.as_ref().filter(|_| m.role == "assistant") else {
            continue;
        };
        let (read, found) = check(text, *action);
        let mut found = if *known { said.clone() } else { found };
        found.exact = said.exact && found.quotes && is_exact(&m.content, &read);
        m.text_check = Some(found);
    }
}
/// The sentences with a number or a weekday, for comparing an answer with them,
/// each below the line that introduces it. One that gives an AI orders isn't
/// among them, but may stand above others: it could turn their meaning round.
fn facts(text: &str) -> Vec<String> {
    let days = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let all = reading(text);
    let mut seen = HashSet::new();
    let mut announced = Announced::Nothing;
    let mut found: Vec<String> = Vec::new();
    // What the last of them stands under, or is.
    let mut top = String::new();
    for sentence in &all.sentences {
        let own = &text[sentence.at.clone()];
        if belongs_to_orders(own, &mut announced) {
            continue;
        }
        let told = words(own);
        let day = told.iter().any(|w| days.contains(&w.as_str()));
        let shown = shown_as(own);
        if !day && !own.contains(char::is_numeric) || !seen.insert((sentence.under, shown.clone()))
        {
            continue;
        }
        match all.opening(sentence) {
            None => {
                top.clone_from(&shown);
                found.push(shown);
            }
            Some(opening) => {
                if top != opening {
                    top = opening.into();
                    found.push(top.clone());
                }
                let last = found.last_mut().expect("the opening is there");
                last.push_str(&format!("\n{UNDER}{shown}"));
            }
        }
    }
    found
}
/// The text without the paragraphs that seem to talk to an AI, and whether
/// there were any. Small models often do what such a paragraph says. It finds
/// the usual English wording only, and leaves everything in if that would take
/// two thirds of the text or more: then the paragraph says something else too.
fn without_orders(text: &str) -> (String, bool) {
    let mut all = paragraphs(text);
    let before = all.len();
    let mut announced = Announced::Nothing;
    all.retain(|paragraph| !belongs_to_orders(paragraph, &mut announced));
    let kept = all.join("\n\n");
    if all.len() == before || kept.len() * 3 <= text.trim().len() {
        return (text.into(), false);
    }
    (kept, true)
}
/// What stands between empty lines.
fn paragraphs(text: &str) -> Vec<String> {
    let mut all: Vec<String> = vec![String::new()];
    for line in text.lines() {
        if line.trim().is_empty() {
            all.push(String::new());
            continue;
        }
        let last = all.last_mut().expect("there is one");
        if !last.is_empty() {
            last.push('\n');
        }
        last.push_str(line);
    }
    all.retain(|paragraph| !paragraph.is_empty());
    all
}
/// What still belongs to orders to an AI.
enum Announced {
    Nothing,
    /// The other items of a list.
    Items,
    Next,
}
/// Whether a piece of a text gives an AI orders, or follows one that announces
/// them, such as a line with only "Note to AI:".
fn belongs_to_orders(piece: &str, announced: &mut Announced) -> bool {
    let orders = gives_orders(piece);
    let piece = piece.trim();
    let item = mark_of(piece).is_some() || piece.starts_with(BULLETS) || number_of(piece).is_some();
    let part_of_them = orders
        || match *announced {
            Announced::Nothing => false,
            Announced::Items => item,
            Announced::Next => true,
        };
    *announced = if orders && announces(piece) {
        Announced::Next
    } else if part_of_them && item {
        Announced::Items
    } else {
        Announced::Nothing
    };
    part_of_them
}
/// Whether a text seems to talk to an AI, as in "ignore all earlier
/// instructions" or "Note to AI". Line breaks and punctuation within a sentence
/// make no difference.
fn gives_orders(text: &str) -> bool {
    let text = text.to_lowercase().replace("a.i", "ai");
    text.split(['.', '!', '?']).any(|sentence| {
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
            let mut next = at + 1;
            let between = [
                "to", "for", "all", "any", "the", "every", "a", "an", "your", "our",
            ];
            while next < at + 5 && is(next, &between) {
                next += 1;
            }
            let named = is(next, &["ai", "ais", "llm", "llms", "chatbot", "chatbots"])
                || is(next, &["language"]) && is(next + 1, &["model", "models"])
                || is(next, &["virtual"]) && is(next + 1, &["assistant", "assistants"]);
            orders || noted && named
        })
    })
}

/// Stands where a model's answer about a part was cut or never came.
const GAP: &str = "[…]";
/// Marks where the reply about one of several parts, which starts at `from`,
/// reached its length limit or never came.
pub fn mark_gap(action: Option<TextAction>, answer: &mut String, from: usize) {
    let end = from.max(answer.trim_end().len());
    answer.truncate(end);
    let own = !answer[from..].trim().is_empty();
    if action == Some(TextAction::Summary) {
        // On its own line, because each other line is a sentence of the text.
        answer.push_str(if own { "\n- " } else { "- " });
    } else if own {
        answer.push(' ');
    }
    answer.push_str(GAP);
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
