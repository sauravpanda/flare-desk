use super::*;

fn folder(root: &str) -> Grant {
    Grant {
        id: "folder".into(),
        device: "laptop".into(),
        label: "Folder".into(),
        root: root.into(),
        created_at: 1,
        revoked_at: None,
    }
}
#[test]
fn some_folders_are_for_no_phone() {
    let home = Some(Path::new("/Users/alex"));
    for (root, refused) in [
        ("/Users/alex/Garden", None),
        ("/Users/alexander", None),
        ("/Volumes/Work/a.b", None),
        ("/Users/alex", Some("home folder")),
        ("/Users", Some("home folder")),
        ("/", Some("home folder")),
        ("/Users/alex/.ssh", Some("hidden folder")),
        ("/Users/alex/.config/notes", Some("hidden folder")),
        ("/Users/alex/Garden\nFolder", Some("line break")),
        ("/Users/alex/\u{202e}Garden", Some("invisible")),
    ] {
        let said = refusal(&folder(root), home);
        match refused {
            None => assert_eq!(said, None, "{root}"),
            Some(why) => assert!(said.is_some_and(|said| said.contains(why)), "{root}"),
        }
    }
    assert!(refusal(&folder("/Users/alex/Garden"), None).is_some());
}
