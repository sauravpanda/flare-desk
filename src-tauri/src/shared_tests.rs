use super::*;

/// A folder of its own for one test, deleted afterwards.
struct Inbox(PathBuf);
impl Inbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("flare-shared-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn put(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), content).unwrap();
    }
    fn left(&self) -> usize {
        fs::read_dir(&self.0).unwrap().count()
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
/// Reads the next text and says that it arrived.
fn text(inbox: &Inbox) -> Option<String> {
    let waiting = next(&inbox.0).unwrap()?;
    done(&inbox.0, &waiting.id).unwrap();
    Some(waiting.captured.text)
}

#[test]
fn keeps_a_text_until_the_page_has_it() {
    let inbox = Inbox::new();
    inbox.put("002-b.json", r#"{"text":"second","more":false}"#);
    inbox.put(
        "001-a.json",
        r#"{"text":"fir\u202est","more":true,"empty":2}"#,
    );
    let first = next(&inbox.0).unwrap().unwrap();
    let Captured {
        text: words,
        truncated,
        empty,
    } = &first.captured;
    assert_eq!((words.as_str(), *truncated, *empty), ("first", true, 2));
    // The page failed before it had it.
    assert_eq!(next(&inbox.0).unwrap().as_ref(), Some(&first));
    done(&inbox.0, &first.id).unwrap();
    done(&inbox.0, &first.id).unwrap();
    assert_eq!(inbox.left(), 1);
    assert_eq!(text(&inbox).as_deref(), Some("second"));
    assert_eq!(text(&inbox), None);
    assert_eq!(inbox.left(), 0);
}
#[test]
fn the_page_gets_one_flat_object() {
    let inbox = Inbox::new();
    inbox.put("1.json", r#"{"text":"one","more":false}"#);
    let page = serde_json::to_value(next(&inbox.0).unwrap()).unwrap();
    let flat = serde_json::json!({ "id": "1", "text": "one", "truncated": false, "empty": 0 });
    assert_eq!(page, flat);
}
#[test]
fn an_id_is_never_a_path() {
    let (inbox, elsewhere) = (Inbox::new(), Inbox::new());
    inbox.put("1.json", r#"{"text":"one","more":false}"#);
    elsewhere.put("2.json", "{}");
    let outside = elsewhere.0.join("2");
    let up = format!(
        "../{}/2",
        elsewhere.0.file_name().unwrap().to_str().unwrap()
    );
    for id in [outside.to_str().unwrap(), &up, "", ".", "1.json", "./1"] {
        done(&inbox.0, id).unwrap();
    }
    assert_eq!((inbox.left(), elsewhere.left()), (1, 1));
}
#[test]
fn nothing_waits_where_nobody_shared() {
    assert_eq!(next(Path::new("/nowhere/Shared")), Ok(None));
    assert_eq!(done(Path::new("/nowhere/Shared"), "1"), Ok(()));
}
#[cfg(unix)]
#[test]
fn keeps_what_it_cannot_read_just_now() {
    use std::os::unix::fs::PermissionsExt;
    let allow = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let inbox = Inbox::new();
    inbox.put("1.json", r#"{"text":"locked","more":false}"#);
    let file = inbox.0.join("1.json");
    allow(&file, 0o000);
    assert_eq!(next(&inbox.0), Err(LATER.into()));
    // It doesn't hold up the others.
    inbox.put("2.json", r#"{"text":"open","more":false}"#);
    assert_eq!(text(&inbox).as_deref(), Some("open"));
    allow(&file, 0o600);
    // The same for the whole folder.
    allow(&inbox.0, 0o000);
    let folder = next(&inbox.0);
    allow(&inbox.0, 0o700);
    assert_eq!(folder, Err(LATER.into()));
    assert_eq!(text(&inbox).as_deref(), Some("locked"));
}
#[test]
fn takes_the_longest_text_the_extension_writes() {
    let inbox = Inbox::new();
    let text = "\\u0001".repeat(39_999);
    inbox.put(
        "1.json",
        format!(r#"{{"text":"{text}a","more":true,"empty":9}}"#),
    );
    assert_eq!(next(&inbox.0).unwrap().unwrap().captured.text, "a");
}
#[test]
fn drops_what_it_cannot_read() {
    let inbox = Inbox::new();
    inbox.put("1.json", "not json");
    inbox.put("2.json", r#"{"text":" \u200b ","more":false}"#);
    inbox.put("3.json", vec![b' '; MAX_BYTES as usize + 1]);
    inbox.put("4.json", r#"{"text":"good","more":false}"#);
    // Being written: not a text yet.
    inbox.put(".5.json.tmp", "{");
    assert_eq!(text(&inbox).as_deref(), Some("good"));
    assert_eq!(text(&inbox), None);
    assert_eq!(inbox.left(), 1);
}
#[cfg(unix)]
#[test]
fn never_follows_a_link() {
    let (inbox, elsewhere) = (Inbox::new(), Inbox::new());
    elsewhere.put("private.json", r#"{"text":"private","more":false}"#);
    let private = elsewhere.0.join("private.json");
    std::os::unix::fs::symlink(&private, inbox.0.join("1.json")).unwrap();
    assert_eq!(text(&inbox), None);
    assert_eq!(inbox.left(), 0);
    assert!(private.exists());
}
