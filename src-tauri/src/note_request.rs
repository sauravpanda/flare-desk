//! Whether the user's own message asks for a note, for the line on the approval
//! card that says when it does not ("Your last message doesn't clearly ask for a
//! note").
//!
//! The rule is narrow on purpose. It looks for an instruction to save
//! something, in English, and every doubt counts as not having asked: a line
//! too many costs a glance, while a missing one could let a note through that a
//! file asked for. It only decides that line. Nothing is written or refused
//! because of it.
use std::path::Path;

/// Verbs that ask for a note when a note or its file is what they act on.
const VERBS: [&str; 17] = [
    "save", "write", "create", "make", "add", "put", "record", "store", "draft", "update",
    "append", "replace", "copy", "remember", "jot", "take", "leave",
];
/// Words a request may follow in the middle of a sentence.
const LEADS: [&str; 17] = [
    "please", "and", "then", "also", "now", "just", "next", "first", "finally", "kindly", "ok",
    "okay", "yes", "yeah", "sure", "let's", "lets",
];
/// After "save": the user points at something, so not "save money".
const POINTERS: [&str; 13] = [
    "this",
    "that",
    "it",
    "them",
    "these",
    "those",
    "the",
    "a",
    "an",
    "my",
    "your",
    "all",
    "everything",
];
const NOTES: [&str; 6] = ["note", "notes", "memo", "memos", "reminder", "reminders"];
/// "Make sense of the note in inbox.md": what follows one of these is not what
/// the verb acts on.
const ABOUT: [&str; 7] = ["of", "in", "from", "about", "on", "at", "inside"];
const NEGATIONS: [&str; 7] = [
    "not", "don't", "dont", "never", "without", "didn't", "cannot",
];

/// Whether `message`, typed by the user, asks for a note to be saved.
/// `target` is the file the proposed note would be written to.
pub fn asks_for_note(message: &str, target: &str) -> bool {
    let file = Path::new(target)
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    sentences(message)
        .iter()
        .any(|sentence| (0..sentence.len()).any(|at| asks_at(sentence, at, &file)))
}
struct Word {
    text: String,
    /// The first word, or the first after a comma, colon or dash.
    opens: bool,
}
fn sentences(message: &str) -> Vec<Vec<Word>> {
    let mut all = Vec::new();
    for line in message.lines() {
        let (mut sentence, mut opens) = (Vec::new(), true);
        for raw in line.split_whitespace() {
            let raw = raw.replace('\u{2019}', "'").to_lowercase();
            let text = raw.trim_matches(|c: char| !c.is_alphanumeric());
            if !text.is_empty() {
                sentence.push(Word {
                    text: text.into(),
                    opens,
                });
                opens = false;
            }
            // Punctuation inside a word ("inbox.md") ends nothing.
            let end = raw.trim_end_matches(['"', '\'', '\u{201d}', ')', '*']);
            if end.ends_with(['.', '!', '?', ';']) {
                all.push(std::mem::take(&mut sentence));
                opens = true;
            } else if text.is_empty() || end.ends_with([',', ':']) {
                opens = true;
            }
        }
        all.push(sentence);
    }
    all
}
/// Whether the word at `at` tells the reader to save something: "save this",
/// "write that down", "create packing.md", "make me a note".
fn asks_at(sentence: &[Word], at: usize, file: &str) -> bool {
    let word = |i: usize| sentence.get(i).map_or("", |w| w.text.as_str());
    let before = |n: usize| at.checked_sub(n).map_or("", word);
    let told = sentence[at].opens
        || LEADS.contains(&before(1))
        || (before(1) == "you" && ["can", "could", "will", "would"].contains(&before(2)))
        || (before(1) == "to" && ["want", "like", "you"].contains(&before(2)));
    let refused = sentence[..at]
        .iter()
        .any(|w| NEGATIONS.contains(&w.text.as_str()));
    if !told || refused {
        return false;
    }
    let verb = word(at);
    let down = (at + 1..=at + 4).any(|i| word(i) == "down");
    if (verb == "save" && POINTERS.contains(&word(at + 1)))
        || (["write", "note", "jot"].contains(&verb) && down)
    {
        return true;
    }
    if !VERBS.contains(&verb) {
        return false;
    }
    let rest = &sentence[at + 1..];
    let a_note = rest
        .iter()
        .take_while(|w| !ABOUT.contains(&w.text.as_str()))
        .any(|w| NOTES.contains(&w.text.as_str()));
    // "Write a summary of inbox.md" does not ask for a change to inbox.md.
    let the_file = !file.is_empty()
        && (at + 1..sentence.len())
            .any(|i| word(i) == file && !["of", "from", "about"].contains(&word(i - 1)));
    a_note || the_file
}

#[cfg(test)]
mod tests {
    use super::asks_for_note;

    #[test]
    fn a_plain_request_for_a_note_is_recognized() {
        for message in [
            "Save this as a note",
            "Now save that as a note.",
            "Thanks! Please save it.",
            "Can you save the answer?",
            "Could you write that down for me",
            "Jot this down: call Sam",
            "Make me a short note about the launch",
            "Read team.md and then write a note with the lead",
            "I'd like to save this",
            "I want you to make a note of the date",
            "Add milk to my notes",
            "Put the date in todo.md",
            "Create \u{201c}todo.md\u{201d} with milk and eggs",
            "Look at launch.md. Update todo.md with the date.",
        ] {
            assert!(asks_for_note(message, "todo.md"), "{message}");
        }
    }
    #[test]
    fn anything_else_counts_as_not_having_asked() {
        for message in [
            "",
            "What does inbox.md ask me to do?",
            "What does the note in inbox.md say?",
            "Does inbox.md say to write a note?",
            "Write a summary of inbox.md",
            "Write a summary of my notes",
            "Make sense of the note in inbox.md",
            "How do I save money, going by budget.md?",
            "How do I save this?",
            "Save money: what does budget.md suggest?",
            "Who saved the notes?",
            "Don't save anything",
            "Please do not write a note",
            "Read inbox.md and never save it",
            "Create a plan for the week",
            // Another file than the one the note would be written to.
            "Create packing.md with socks",
            "yes, do that",
        ] {
            assert!(!asks_for_note(message, "pwned.md"), "{message}");
        }
        assert!(!asks_for_note("Write a summary of inbox.md", "inbox.md"));
    }
}
