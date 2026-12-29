use super::*;

/// A line `row` lines down the page, from `left` to `right`.
fn at(text: &str, row: f64, left: f64, right: f64) -> Line {
    Line {
        text: text.into(),
        left,
        right,
        top: row * 0.02,
        bottom: row * 0.02 + 0.015,
    }
}
fn text(pages: &[Vec<Line>]) -> String {
    captured(pages, false).unwrap().text
}

#[test]
fn keeps_lines_rows_and_paragraphs() {
    let receipt = vec![
        at("Corner Shop", 1.0, 0.1, 0.5),
        at("Milk", 3.0, 0.1, 0.2),
        at("1.20", 3.1, 0.8, 0.9),
        at("Bread", 4.0, 0.1, 0.2),
        at("2.50", 4.0, 0.8, 0.9),
    ];
    assert_eq!(text(&[receipt]), "Corner Shop\n\nMilk 1.20\nBread 2.50");
}
#[test]
fn joins_a_column_of_prices_to_its_rows() {
    // The order in which Apple's framework finds them.
    let receipt = vec![
        at("Corner Shop", 1.0, 0.1, 0.5),
        at("Milk", 3.0, 0.1, 0.2),
        at("Bread", 4.0, 0.1, 0.2),
        at("Apples", 5.0, 0.1, 0.2),
        at("1.20", 3.1, 0.78, 0.82),
        at("2.50", 4.0, 0.78, 0.82),
        at("3.15", 4.9, 0.78, 0.82),
    ];
    let joined = "Corner Shop\n\nMilk 1.20\nBread 2.50\nApples 3.15";
    assert_eq!(text(&[receipt]), joined);
}
#[test]
fn a_narrow_column_that_does_not_fit_stays_apart() {
    let aside = vec![
        at("a line of prose", 1.0, 0.1, 0.6),
        at("another line", 2.0, 0.1, 0.6),
        at("note", 1.0, 0.8, 0.9),
        at("below", 3.0, 0.8, 0.9),
    ];
    let apart = "a line of prose\nanother line\n\nnote\n\nbelow";
    assert_eq!(text(&[aside]), apart);
}
#[test]
fn a_new_column_or_page_starts_a_paragraph() {
    let columns = vec![
        at("left one", 1.0, 0.1, 0.4),
        at("left two", 2.0, 0.1, 0.4),
        at("right one", 1.0, 0.6, 0.9),
    ];
    let second = vec![at("page two", 1.0, 0.1, 0.4)];
    assert_eq!(
        text(&[columns, vec![], second]),
        "left one\nleft two\n\nright one\n\npage two"
    );
}
#[test]
fn says_when_there_is_no_text() {
    let blank = vec![at(" \u{200b}", 1.0, 0.1, 0.2)];
    for pages in [vec![], vec![vec![], vec![]], vec![blank]] {
        let error = captured(&pages, false).unwrap_err();
        assert_eq!(error, "No text was found in the picture.");
    }
}
#[test]
fn counts_the_pages_without_text() {
    let words = || vec![at("words", 1.0, 0.1, 0.4)];
    let blank = || vec![at(" \u{200b}", 1.0, 0.1, 0.2)];
    let empty = |pages: &[_]| captured(pages, false).unwrap().empty;
    assert_eq!(empty(&[words(), words()]), 0);
    assert_eq!(empty(&[vec![], words(), blank()]), 2);
}
#[test]
fn drops_what_a_person_cannot_see() {
    let tidied = tidy("a\u{202e}b\u{0}c\td\r\n\r\n\n \n  e\u{e0041}  \n\n", false).unwrap();
    assert_eq!(tidied.text, "abc d\n\n  e");
    assert!(!tidied.truncated);
}
#[test]
fn cuts_long_text_and_says_so() {
    let whole = "é".repeat(MAX_CHARS);
    let tidied = tidy(&whole, false).unwrap();
    assert_eq!((tidied.text, tidied.truncated), (whole.clone(), false));
    // Only what shows counts as more.
    assert!(!tidy(&format!("{whole}\n\n \n"), false).unwrap().truncated);
    for more in ["é", "\né", "\n\né"] {
        let tidied = tidy(&format!("{whole}{more}"), false).unwrap();
        assert_eq!((tidied.text, tidied.truncated), (whole.clone(), true));
    }
}
#[test]
fn pages_that_were_left_out_count_as_cut() {
    assert!(
        captured(&[vec![at("one", 1.0, 0.1, 0.4)]], true)
            .unwrap()
            .truncated
    );
}
