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
fn text(inbox: &Inbox) -> Option<String> {
    take(&inbox.0).unwrap().map(|shared| shared.text)
}

#[test]
fn takes_each_text_once_the_oldest_first() {
    let inbox = Inbox::new();
    inbox.put("002-b.json", r#"{"text":"second","more":false}"#);
    inbox.put("001-a.json", r#"{"text":"fir\u202est","more":true}"#);
    let first = take(&inbox.0).unwrap().unwrap();
    assert_eq!((first.text.as_str(), first.truncated), ("first", true));
    assert_eq!(inbox.left(), 1);
    assert_eq!(text(&inbox).as_deref(), Some("second"));
    assert_eq!(inbox.left(), 0);
    assert_eq!(text(&inbox), None);
}
#[test]
fn nothing_waits_where_nobody_shared() {
    assert_eq!(take(Path::new("/nowhere/Shared")), Ok(None));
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
