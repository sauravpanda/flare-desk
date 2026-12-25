//! Argument checks every backend applies before touching the phone. The
//! model's output is never trusted; a bad argument is explained in words the
//! model can act on.
use crate::{
    error::{Error, Result},
    models::*,
};

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

pub fn tree_options(options: &TreeOptions) -> Result<()> {
    let range = |name: &str, value: u32, max: u32| {
        if value == 0 || value > max {
            Err(invalid(format!("\"{name}\" must be between 1 and {max}.")))
        } else {
            Ok(())
        }
    };
    range("maxDepth", options.max_depth, MAX_TREE_DEPTH)?;
    range("maxNodes", options.max_nodes, MAX_TREE_NODES)?;
    range("maxTextChars", options.max_text_chars, MAX_TEXT_CHARS)
}

pub fn point(point: Point) -> Result<()> {
    let ok = |v: i32| (0..=MAX_COORDINATE).contains(&v);
    if ok(point.x) && ok(point.y) {
        Ok(())
    } else {
        Err(invalid(format!(
            "Coordinates must be screen pixels between 0 and {MAX_COORDINATE}."
        )))
    }
}

pub fn tap(tap: &Tap) -> Result<()> {
    match tap.target {
        Target::Point { x, y } => point(Point { x, y }),
        Target::Node { .. } => Ok(()),
    }
}

pub fn type_text(input: &TypeText) -> Result<()> {
    if input.text.chars().count() > MAX_TYPE_CHARS {
        return Err(invalid(format!(
            "\"text\" is longer than {MAX_TYPE_CHARS} characters."
        )));
    }
    if input
        .text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(invalid(
            "\"text\" may not contain control characters other than newline and tab.",
        ));
    }
    Ok(())
}

pub fn swipe(swipe: &Swipe) -> Result<()> {
    point(swipe.from)?;
    point(swipe.to)?;
    if !(MIN_SWIPE_MS..=MAX_SWIPE_MS).contains(&swipe.duration_ms) {
        return Err(invalid(format!(
            "\"durationMs\" must be between {MIN_SWIPE_MS} and {MAX_SWIPE_MS}."
        )));
    }
    if swipe.from == swipe.to {
        return Err(invalid(
            "A swipe needs two different points; use tap for one.",
        ));
    }
    // Points are range-checked above, so this cannot overflow.
    let (dx, dy) = (
        i64::from(swipe.to.x - swipe.from.x),
        i64::from(swipe.to.y - swipe.from.y),
    );
    let squared = dx * dx + dy * dy;
    if squared < i64::from(MIN_SWIPE_DISTANCE).pow(2) {
        return Err(invalid(format!(
            "A swipe must cover at least {MIN_SWIPE_DISTANCE} pixels; a shorter one acts as a tap."
        )));
    }
    // distance / seconds < speed, squared to stay in integers.
    if squared * 1_000_000 < (MIN_SWIPE_SPEED * i64::from(swipe.duration_ms)).pow(2) {
        return Err(invalid(format!(
            "The swipe is too slow and would act as a long press; move at least {MIN_SWIPE_SPEED} pixels per second."
        )));
    }
    Ok(())
}

pub fn press(press: &Press) -> Result<()> {
    if press.key == Key::Back && press.generation.is_none() {
        return Err(invalid(
            "\"generation\" is required for back: read the screen first.",
        ));
    }
    Ok(())
}

/// An Android package name: dot-separated Java identifiers, at least two.
pub fn package(package: &str) -> Result<()> {
    let segment_ok = |s: &str| {
        let mut chars = s.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let segments: Vec<&str> = package.split('.').collect();
    if package.len() > MAX_PACKAGE_CHARS
        || segments.len() < 2
        || !segments.iter().all(|s| segment_ok(s))
    {
        return Err(invalid(format!(
            "\"{package}\" is not an Android package name (for example com.android.settings)."
        )));
    }
    Ok(())
}

pub fn screenshot_options(options: &ScreenshotOptions) -> Result<()> {
    if !(MIN_SCREENSHOT_DIMENSION..=MAX_SCREENSHOT_DIMENSION).contains(&options.max_dimension) {
        return Err(invalid(format!(
            "\"maxDimension\" must be between {MIN_SCREENSHOT_DIMENSION} and {MAX_SCREENSHOT_DIMENSION}."
        )));
    }
    if !(10..=100).contains(&options.quality) {
        return Err(invalid("\"quality\" must be between 10 and 100."));
    }
    Ok(())
}
