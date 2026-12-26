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
        ("/System/Volumes/Data/Users/alex", Some("home folder")),
        ("/System/Volumes/Data", Some("home folder")),
        ("/Users/alex/Library", Some("Library")),
        ("/Users/alex/Library/Mail", Some("Library")),
        ("/Users/alex/Library books", None),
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
/// The same folders by another path, as macOS has for everything on its disk.
/// `canonicalize` keeps that one as it is.
#[cfg(target_os = "macos")]
#[test]
fn another_path_to_the_same_folder_changes_nothing() {
    let base = std::env::temp_dir().canonicalize().unwrap();
    let base = base.join(format!("desk-home-{}", crate::contract::id()));
    let home = base.join("alex");
    std::fs::create_dir_all(home.join("Library/Mail")).unwrap();
    std::fs::create_dir_all(home.join("Garden")).unwrap();
    let second = |path: &Path| {
        let path = Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
        assert_eq!(path.canonicalize().unwrap(), path);
        path
    };
    let said = |path: &Path| refusal(&folder(second(path).to_str().unwrap()), Some(&home));
    let refused = |path: &Path, why| said(path).is_some_and(|said| said.contains(why));
    assert!(refused(&home, "home folder"));
    assert!(refused(&base, "home folder"));
    assert!(refused(&home.join("Library"), "Library"));
    assert!(refused(&home.join("Library/Mail"), "Library"));
    assert_eq!(said(&home.join("Garden")), None);
    // Nor does the label give the account's name away.
    let label = |path: &Path, name: &str| {
        let mut grant = folder(second(path).to_str().unwrap());
        grant.label = name.into();
        let mut other = folder("/x/Work/Garden");
        other.label = "Garden".into();
        crate::remote::label_beside(&[grant.clone(), other], &grant, Some(&home))
    };
    assert_eq!(label(&home, "alex"), "Home folder");
    let garden = label(&home.join("Garden"), "Garden");
    assert_eq!(garden, "Garden (in the home folder)");
    std::fs::remove_dir_all(base).unwrap();
}
