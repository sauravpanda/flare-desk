//! Text that the user brings into the app from the camera or a photo. It comes
//! from outside, so it is data: it is tidied and cut here, goes to the page, and
//! no model sees it until the user asks something about it.
use serde::Serialize;

/// Far more than a model on a phone can take at once.
pub const MAX_CHARS: usize = 20_000;

#[derive(Debug, PartialEq, Serialize)]
pub struct Captured {
    pub text: String,
    /// There was more text than this.
    pub truncated: bool,
    /// Pages or photos in which no text was found.
    pub empty: usize,
}

/// A line of text on a page, as in `tauri_plugin_capture::Line`.
pub struct Line {
    pub text: String,
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

/// Characters that show nothing or turn the text around, with which a text can
/// say one thing to a person and another to a model.
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
        || (c.is_control() && c != '\n')
}

fn visible(text: &str) -> bool {
    text.chars().any(|c| !invisible(c) && !c.is_whitespace())
}

/// The text of pages that were read. `more` says that some were left out.
pub fn captured(pages: &[Vec<Line>], more: bool) -> Result<Captured, String> {
    let pages: Vec<_> = pages.iter().map(|lines| page(lines)).collect();
    let empty = pages.iter().filter(|page| !visible(page)).count();
    let captured = tidy(&pages.join("\n\n"), more).ok_or("No text was found in the picture.")?;
    Ok(Captured { empty, ..captured })
}

/// Wider than a price or a date, narrower than a column of prose. As a part of
/// the page's width.
const NARROW: f64 = 0.2;

struct Row {
    text: String,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}
impl Row {
    fn height(&self) -> f64 {
        self.bottom - self.top
    }
    /// Whether `piece` is beside this row, on its right.
    fn beside(&self, piece: &Row) -> bool {
        let shared = self.bottom.min(piece.bottom) - self.top.max(piece.top);
        shared > self.height().min(piece.height()) / 2.0 && piece.left >= self.right
    }
    fn join(&mut self, piece: &Row) {
        self.text.push(' ');
        self.text.push_str(&piece.text);
        self.right = piece.right;
    }
}

/// The lines in the order they were found, which goes down one column and then
/// the next. The prices of a receipt are found as a column of their own too, so
/// a narrow one that fits the rows before it is joined to them.
fn page(lines: &[Line]) -> String {
    let mut columns: Vec<Vec<Row>> = Vec::new();
    for line in lines {
        let row = Row {
            text: line.text.trim().into(),
            left: line.left,
            right: line.right,
            top: line.top,
            bottom: line.bottom,
        };
        match columns.last_mut() {
            Some(column) if column.last().is_some_and(|last| last.beside(&row)) => {
                column.last_mut().unwrap().join(&row);
            }
            Some(column) if column.last().is_some_and(|last| row.top > last.top) => {
                column.push(row);
            }
            _ => columns.push(vec![row]),
        }
    }
    let mut blocks: Vec<Vec<Row>> = Vec::new();
    for column in columns {
        let narrow = column.iter().all(|row| row.right - row.left < NARROW);
        if let Some(before) = blocks.last_mut().filter(|_| narrow) {
            let rows: Option<Vec<usize>> = column
                .iter()
                .map(|piece| before.iter().position(|row| row.beside(piece)))
                .collect();
            if let Some(rows) = rows {
                for (row, piece) in rows.into_iter().zip(&column) {
                    before[row].join(piece);
                }
                continue;
            }
        }
        blocks.push(column);
    }
    let blocks: Vec<String> = blocks.iter().map(|rows| paragraphs(rows)).collect();
    blocks.join("\n\n")
}
/// Rows with an empty line where the page has a larger gap.
fn paragraphs(rows: &[Row]) -> String {
    let mut text = String::new();
    for (n, row) in rows.iter().enumerate() {
        if let Some(last) = n.checked_sub(1).map(|n| &rows[n]) {
            let gap = row.top - last.bottom;
            let wide = gap > row.height().min(last.height()) * 0.9;
            text.push_str(if wide { "\n\n" } else { "\n" });
        }
        text.push_str(&row.text);
    }
    text
}

/// Visible text with at most one empty line in a row, cut to `MAX_CHARS`.
/// Nothing if none is left.
pub fn tidy(text: &str, more: bool) -> Option<Captured> {
    let mut tidied = String::new();
    let mut count = 0;
    let mut breaks = 0;
    // Text of any length can come in, so this stops once it has enough.
    let mut truncated = more;
    let text = text.replace("\r\n", "\n");
    'lines: for line in text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        let shown = line.chars().map(|c| if c == '\t' { ' ' } else { c });
        let line: String = shown.filter(|c| !invisible(*c)).collect();
        let line = line.trim_end();
        if line.trim().is_empty() {
            breaks += 1;
            continue;
        }
        if !tidied.is_empty() {
            let between = if breaks > 0 { "\n\n" } else { "\n" };
            tidied.push_str(between);
            count += between.len();
        }
        breaks = 0;
        for c in line.chars() {
            if count >= MAX_CHARS {
                truncated = true;
                break 'lines;
            }
            tidied.push(c);
            count += 1;
        }
    }
    let end = tidied.trim_end().len();
    tidied.truncate(end);
    (!tidied.is_empty()).then_some(Captured {
        text: tidied,
        truncated,
        empty: 0,
    })
}

#[cfg(target_os = "ios")]
pub mod commands {
    use super::*;
    use tauri_plugin_capture::{Capture, Source, Stopped};

    type Reader<'a> = tauri::State<'a, Capture<tauri::Wry>>;

    /// Reads text from paper with the camera. Nothing if the user cancelled.
    #[tauri::command]
    pub async fn capture_scan(reader: Reader<'_>) -> Result<Option<Captured>, String> {
        read(reader, Source::Camera).await
    }
    /// Reads text from photos that the user chooses. Nothing if they cancelled.
    #[tauri::command]
    pub async fn capture_photo(reader: Reader<'_>) -> Result<Option<Captured>, String> {
        read(reader, Source::Photos).await
    }
    async fn read(reader: Reader<'_>, source: Source) -> Result<Option<Captured>, String> {
        let read = match reader.read(source, MAX_CHARS).await {
            Ok(read) => read,
            Err(Stopped::Cancelled) => return Ok(None),
            Err(why) => return Err(explain(why, source).into()),
        };
        let line = |line: tauri_plugin_capture::Line| Line {
            text: line.text,
            left: line.left,
            right: line.right,
            top: line.top,
            bottom: line.bottom,
        };
        let pages: Vec<Vec<Line>> = read
            .pages
            .into_iter()
            .map(|page| page.into_iter().map(line).collect())
            .collect();
        captured(&pages, read.more).map(Some)
    }
    fn explain(why: Stopped, source: Source) -> &'static str {
        match (why, source) {
            (Stopped::NoCamera, _) => "This device can't scan. Choose a photo instead.",
            (Stopped::Refused, _) => {
                "Flare Desk may not use the camera. Allow it in the Settings app under Flare Desk, or choose a photo instead."
            }
            (Stopped::Busy, _) => "Finish what is open first, then try again.",
            (_, Source::Camera) => "The scan didn't work. Try again.",
            (_, Source::Photos) => "A photo couldn't be read. Try again, or choose another one.",
        }
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
