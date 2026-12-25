//! Whether a message that names one file also points at something else to
//! compare it with or look up, so that the one file is likely not enough.
//!
//! Narrow on purpose, and English only, like `note_request.rs`. A miss leaves
//! the model with the one file. A match costs it that file's text up front, and
//! small models often don't open a file by themselves.

/// Between the file and something else: "launch.md against the budget".
const JOINS: [&str; 7] = ["and", "with", "against", "versus", "vs", "to", "plus"];
const POINTERS: [&str; 6] = ["the", "our", "my", "your", "this", "that"];

pub fn points_at_another(text: &str, file: &str) -> bool {
    let text = text.to_lowercase();
    let name = file.rsplit('/').next().unwrap_or(file).to_lowercase();
    let mut elsewhere = false;
    for sentence in sentences(&text) {
        let named = sentence.contains(&name);
        // One word for the file, also when its name has spaces.
        let sentence = sentence.replace(&name, "\u{0}");
        let words: Vec<&str> = sentence
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\u{0}'))
            .map(|w| if w.contains('\u{0}') { "\u{0}" } else { w })
            .filter(|w| !w.is_empty())
            .collect();
        // "launch.md and the budget", "launch.md against our plan"
        elsewhere |= words
            .windows(3)
            .any(|w| w[0] == "\u{0}" && JOINS.contains(&w[1]) && POINTERS.contains(&w[2]));
        // "compare launch.md with the budget", "how does it compare to ours"
        let compared = words.iter().position(|w| w.starts_with("compar"));
        elsewhere |= compared.is_some_and(|at| {
            let after = &words[at..];
            after.iter().any(|w| ["with", "to", "against"].contains(w))
        });
        // "Look up the team lead too", in a sentence that doesn't name the file
        elsewhere |= !named && words.windows(2).any(|w| w == ["look", "up"]);
    }
    elsewhere
}
/// Split where a sentence ends, and not inside "launch.md".
fn sentences(text: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    for word in text.split_whitespace() {
        let sentence = found.last_mut().expect("there is always one");
        sentence.push_str(word);
        sentence.push(' ');
        if word.ends_with(['.', '?', '!', ';']) {
            found.push(String::new());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::points_at_another;

    #[test]
    fn something_else_to_compare_with_or_look_up() {
        for text in [
            "Compare plan.md with last year's numbers",
            "How does plan.md compare to the old one?",
            "What do plan.md and the roadmap say about June?",
            "Check plan.md against our goals.",
            "Summarise plan.md. Then look up who owns it.",
            "Is \"plan.md\" and the roadmap in line?",
        ] {
            assert!(points_at_another(text, "work/plan.md"), "{text}");
        }
    }
    #[test]
    fn one_file_is_enough() {
        for text in [
            "What does plan.md say?",
            "Look up the date in plan.md",
            "Compare the two dates in plan.md",
            "What does plan.md say about the date and the city?",
            "What is in plan.md, and when was it written?",
            "Summarise plan.md and list the dates",
            "Read plan.md. Who wrote it?",
        ] {
            assert!(!points_at_another(text, "plan.md"), "{text}");
        }
    }
}
