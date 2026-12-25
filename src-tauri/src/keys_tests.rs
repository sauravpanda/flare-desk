use super::*;
use crate::remote::{Authorization, Hello, Request};
use std::path::PathBuf;

const NONCE: &str = "000102030405060708090a0b0c0d0e0f";
const ADDRESS: &str = "https://laptop.example-name.ts.net:7443";

fn key(role: KeyRole) -> KeyId {
    KeyId::new(role, "first").unwrap()
}
/// A folder that is removed with the test.
struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("desk-keys-{}", crate::contract::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn request() -> Request<'static> {
    Request {
        host: "host-1",
        method: "GET",
        target: "/v1/tasks",
        body: b"",
    }
}
/// What every store promises, whatever protects its keys.
fn keeps_its_promises(store: &dyn KeyStore) {
    let id = key(KeyRole::Host);
    let other = KeyId::new(KeyRole::Host, "second").unwrap();
    let sign = |id: &KeyId, text: &[u8]| store.sign(id, text, Consent::NotNeeded);

    // Missing is an error, every time, and asking makes nothing.
    for _ in 0..2 {
        assert_eq!(store.public_key(&id), Err(KeyError::Missing));
        assert_eq!(sign(&id, b"text"), Err(KeyError::Missing));
    }
    let public = store.create(&id).unwrap();
    assert_eq!(store.public_key(&id), Ok(public));
    // Creating again changes nothing.
    assert_eq!(store.create(&id), Err(KeyError::Exists));
    assert_eq!(store.public_key(&id), Ok(public));

    // Its signatures are the ones the other device accepts.
    let hello = Hello::sign(NONCE, ADDRESS, "host-1", 1, "0.1.0", |t| sign(&id, t)).unwrap();
    assert_eq!(hello.verify(NONCE, ADDRESS, &public), Ok(()));
    let auth = Authorization::sign(&request(), "device-1", 1, [1; 16], |t| sign(&id, t)).unwrap();
    assert_eq!(auth.verify(&request(), &public), Ok(()));
    // Text that can't be signed is refused as such.
    let bad = Hello::sign(NONCE, ADDRESS, "a\nb", 1, "0.1.0", |t| sign(&id, t));
    assert_eq!(bad, Err(KeyError::WrongUse));

    // Names and roles are separate keys.
    assert_eq!(store.public_key(&other), Err(KeyError::Missing));
    let device = key(KeyRole::Device);
    assert_eq!(store.public_key(&device), Err(KeyError::Missing));
    let second = store.create(&other).unwrap();
    assert_ne!(second, public);
    assert_eq!(
        hello.verify(NONCE, ADDRESS, &second),
        Err(AuthError::BadSignature)
    );

    // A question to the user goes with approval keys and no others.
    assert_eq!(
        store.sign(&id, b"text", Consent::Ask("Create a note")),
        Err(KeyError::WrongUse)
    );
    let approval = key(KeyRole::Approval);
    for consent in [Consent::NotNeeded, Consent::Ask(""), Consent::Ask(" \n")] {
        assert_eq!(
            store.sign(&approval, b"text", consent),
            Err(KeyError::WrongUse)
        );
    }

    // Deleting is final, repeatable and touches one key. A key made afterwards
    // is a different one.
    store.delete(&id).unwrap();
    store.delete(&id).unwrap();
    assert_eq!(sign(&id, b"text"), Err(KeyError::Missing));
    assert_eq!(store.public_key(&other), Ok(second));
    assert_ne!(store.create(&id).unwrap(), public);
    store.delete(&id).unwrap();
    store.delete(&other).unwrap();
}
/// A store with no way to ask for the user holds no approval key.
fn refuses_approval_keys(store: &dyn KeyStore) {
    let id = key(KeyRole::Approval);
    assert_eq!(store.create(&id), Err(KeyError::Unsupported));
    assert_eq!(store.public_key(&id), Err(KeyError::Unsupported));
    assert_eq!(
        store.sign(&id, b"text", Consent::Ask("Create a note")),
        Err(KeyError::Unsupported)
    );
}

#[test]
fn memory_store_keeps_its_promises() {
    keeps_its_promises(&InMemory::default());
}
#[test]
fn an_approval_key_asks_the_user_for_every_signature() {
    let store = InMemory::default();
    let id = key(KeyRole::Approval);
    let public = store.create(&id).unwrap();
    assert_eq!(store.public_key(&id), Ok(public));
    assert!(store.asked.lock().unwrap().is_empty());
    let ask = |reason| store.sign(&id, b"text", Consent::Ask(reason));
    ask("Create a.md").unwrap();
    ask("Create b.md").unwrap();
    assert_eq!(*store.asked.lock().unwrap(), ["Create a.md", "Create b.md"]);
    store
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(ask("Create c.md"), Err(KeyError::Refused));
    // Saying no leaves the key as it was.
    assert_eq!(store.public_key(&id), Ok(public));
}
#[test]
fn a_platform_without_a_store_refuses_everything() {
    let id = key(KeyRole::Host);
    assert_eq!(NoStore.create(&id), Err(KeyError::Unsupported));
    assert_eq!(NoStore.public_key(&id), Err(KeyError::Unsupported));
    let signed = NoStore.sign(&id, b"text", Consent::NotNeeded);
    assert_eq!(signed, Err(KeyError::Unsupported));
    assert_eq!(NoStore.protection(), Protection::None);
}
#[test]
fn key_names_are_plain() {
    let long = "a".repeat(65);
    for name in ["", ".", "..", "a/b", "a.b", "a b", "a\n", "é", &long] {
        assert_eq!(
            KeyId::new(KeyRole::Host, name),
            Err(KeyError::WrongUse),
            "{name:?}"
        );
    }
}
#[cfg(debug_assertions)]
#[test]
fn software_store_keeps_its_promises_across_restarts() {
    let folder = Folder::new();
    keeps_its_promises(&Software::new(&folder.0));
    refuses_approval_keys(&Software::new(&folder.0));
    let id = key(KeyRole::Host);
    let public = Software::new(&folder.0).create(&id).unwrap();
    let store = Software::new(&folder.0);
    assert_eq!(store.public_key(&id), Ok(public));

    let file = store.path(&id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |mode| std::fs::set_permissions(&file, PermissionsExt::from_mode(mode)).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        mode(0o000);
        assert_eq!(store.public_key(&id), Err(KeyError::Refused));
        assert_eq!(store.create(&id), Err(KeyError::Exists));
        mode(0o600);
    }
    // A damaged key is reported and left for the user, never replaced.
    let stored = std::fs::read(&file).unwrap();
    for damage in [&b""[..], b"not a key", &stored[..stored.len() - 1]] {
        std::fs::write(&file, damage).unwrap();
        assert_eq!(store.public_key(&id), Err(KeyError::Damaged));
        assert_eq!(store.create(&id), Err(KeyError::Exists));
        assert_eq!(std::fs::read(&file).unwrap(), damage);
    }
}
#[test]
fn nothing_printed_holds_a_secret() {
    let (_, stored) = SoftKey::generate().unwrap();
    // Part of the private number, which follows a 36-byte header.
    let secret = &stored[40..48];
    let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    let list = format!("{secret:?}").replace(['[', ']'], "");
    let mut printed = vec![format!("{:?}", NoStore)];
    let errors = [
        KeyError::Missing,
        KeyError::Exists,
        KeyError::Refused,
        KeyError::Damaged,
        KeyError::WrongUse,
        KeyError::Unsupported,
        KeyError::Unavailable(-1),
    ];
    printed.extend(
        errors
            .iter()
            .flat_map(|e| [format!("{e:?}"), e.to_string()]),
    );
    #[cfg(debug_assertions)]
    {
        let folder = Folder::new();
        let store = Software::new(&folder.0);
        std::fs::create_dir(&store.folder).unwrap();
        std::fs::write(store.path(&key(KeyRole::Host)), &stored).unwrap();
        store.public_key(&key(KeyRole::Host)).unwrap();
        printed.push(format!("{store:?}"));
        // What a damaged key held isn't quoted either.
        std::fs::write(
            store.path(&key(KeyRole::Host)),
            [&stored[..], b"x"].concat(),
        )
        .unwrap();
        let error = store.public_key(&key(KeyRole::Host)).unwrap_err();
        printed.push(format!("{error:?} {error}"));
    }
    for text in printed {
        assert!(!text.contains(&hex) && !text.contains(&list), "{text}");
    }
}

/// A keychain file of our own. The user's keychains are never opened, and
/// prompts are turned off for this process, so a mistake fails instead of
/// asking whoever is at the computer.
#[cfg(target_os = "macos")]
mod temporary_keychain {
    use super::*;
    use crate::keys::keychain::Keychain;
    use security_framework::os::macos::keychain::{CreateOptions, SecKeychain};
    use std::{path::Path, process::Command};

    const PASSWORD: &str = "only for this test";

    fn security(arguments: &[&str], path: Option<&Path>) -> String {
        let mut command = Command::new("/usr/bin/security");
        command.args(arguments).args(path);
        let output = command.output().unwrap();
        assert!(output.status.success(), "security {arguments:?}");
        String::from_utf8(output.stdout).unwrap()
    }
    struct Temporary {
        path: PathBuf,
        _folder: Folder,
    }
    impl Temporary {
        fn new() -> Self {
            let folder = Folder::new();
            let path = folder.0.join("test.keychain");
            let made = Self {
                path,
                _folder: folder,
            };
            CreateOptions::new()
                .password(PASSWORD)
                .create(&made.path)
                .unwrap();
            made
        }
        /// As a newly started app would see it.
        fn store(&self) -> Keychain {
            let path = self.path.clone();
            Keychain::within("test.flare-desk", move || SecKeychain::open(&path))
        }
        fn unlock(&self) {
            let mut keychain = SecKeychain::open(&self.path).unwrap();
            keychain.unlock(Some(PASSWORD)).unwrap();
        }
    }
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = Command::new("/usr/bin/security")
                .arg("delete-keychain")
                .arg(&self.path)
                .output();
        }
    }

    // One test, because turning prompts off applies to the whole process.
    #[test]
    fn keychain_store_keeps_its_promises() {
        let _no_prompts = SecKeychain::disable_user_interaction().unwrap();
        let users = security(&["list-keychains"], None);
        let default = security(&["default-keychain"], None);
        let temporary = Temporary::new();
        // Making the file left the user's own list and default alone.
        assert_eq!(security(&["list-keychains"], None), users);
        assert_eq!(security(&["default-keychain"], None), default);

        keeps_its_promises(&temporary.store());
        refuses_approval_keys(&temporary.store());

        // The key survives a restart.
        let id = key(KeyRole::Host);
        let public = temporary.store().create(&id).unwrap();
        let running = temporary.store();
        assert_eq!(running.public_key(&id), Ok(public));

        // Locked: an app that has read its key goes on, a new one is refused,
        // and neither gets a new identity.
        security(&["lock-keychain"], Some(&temporary.path));
        assert!(running.sign(&id, b"text", Consent::NotNeeded).is_ok());
        let started = temporary.store();
        assert_eq!(started.public_key(&id), Err(KeyError::Refused));
        assert_eq!(
            started.sign(&id, b"text", Consent::NotNeeded),
            Err(KeyError::Refused)
        );
        assert!(started.create(&id).is_err());
        temporary.unlock();
        assert_eq!(started.public_key(&id), Ok(public));

        // Something else under the key's name is reported, not replaced.
        let device = key(KeyRole::Device);
        SecKeychain::open(&temporary.path)
            .unwrap()
            .add_generic_password("test.flare-desk.phone-access", &device.label(), b"junk")
            .unwrap();
        assert_eq!(started.public_key(&device), Err(KeyError::Damaged));
        assert_eq!(started.create(&device), Err(KeyError::Exists));
        assert_eq!(
            format!("{started:?}"),
            "Keychain { service: \"test.flare-desk.phone-access\", .. }"
        );

        // A keychain that isn't there is an error too.
        let gone = Keychain::within("test.flare-desk", || {
            SecKeychain::open("/nonexistent.keychain")
        });
        assert!(gone.public_key(&id).is_err());

        let path = temporary.path.clone();
        drop(temporary);
        assert!(!path.exists());
        assert_eq!(security(&["list-keychains"], None), users);
        assert_eq!(security(&["default-keychain"], None), default);
    }
}
