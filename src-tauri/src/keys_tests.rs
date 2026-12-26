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

    // The list has each key of the role asked for, and no other.
    let listed = |role| {
        let mut names: Vec<_> = store.list(role).unwrap();
        names.sort_by(|a, b| a.name().cmp(b.name()));
        names
    };
    assert_eq!(listed(KeyRole::Host), [id.clone(), other.clone()]);
    assert_eq!(listed(KeyRole::Device), []);
    store.create(&device).unwrap();
    assert_eq!(listed(KeyRole::Device), [device.clone()]);
    store.delete(&device).unwrap();
    assert_eq!(listed(KeyRole::Device), []);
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
    for refused in [KeyError::Refused, KeyError::Cancelled, KeyError::LockedOut] {
        *store.refuse.lock().unwrap() = Some(refused);
        assert_eq!(ask("Create c.md"), Err(refused));
    }
    // Saying no leaves the key as it was.
    assert_eq!(store.public_key(&id), Ok(public));
}
#[test]
fn each_answer_to_the_question_for_the_user_has_its_own_meaning() {
    use KeyError::*;
    for (code, meaning) in [
        (-1, Refused),
        (-2, Cancelled),
        (-4, Cancelled),
        (-9, Cancelled),
        (-5, NoPasscode),
        (-8, LockedOut),
        (-1004, Refused),
        (-1020, Unavailable(-1020)),
    ] {
        assert_eq!(presence_error(code), meaning, "{code}");
    }
}
#[test]
fn a_platform_without_a_store_refuses_everything() {
    let id = key(KeyRole::Host);
    assert_eq!(NoStore.create(&id), Err(KeyError::Unsupported));
    assert_eq!(NoStore.public_key(&id), Err(KeyError::Unsupported));
    let signed = NoStore.sign(&id, b"text", Consent::NotNeeded);
    assert_eq!(signed, Err(KeyError::Unsupported));
    assert_eq!(NoStore.list(KeyRole::Host), Err(KeyError::Unsupported));
    assert_eq!(NoStore.protection(), Protection::None);
}
/// A locked device says -25308. Taken for a missing key, that could make the
/// phone think it isn't paired.
#[cfg(target_os = "macos")]
#[test]
fn a_locked_device_is_not_a_missing_key() {
    assert_eq!(apple_error(-25308), KeyError::Refused);
    assert_eq!(apple_error(-25300), KeyError::Missing);
    assert_eq!(apple_error(-34018), KeyError::Unavailable(-34018));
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
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        os::unix::ffi::OsStrExt,
        path::Path,
        ptr::null,
    };

    const PASSWORD: &str = "only for this test";

    // Called here and not through /usr/bin/security: a program holds a copy of
    // every open socket and file of these tests for a moment while it starts.
    // Another test's port, or the lock on its store, then stays in use after
    // it was closed. So no test should start a program.
    type Ref = *const c_void;
    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainOpen(path: *const c_char, keychain: *mut Ref) -> i32;
        fn SecKeychainLock(keychain: Ref) -> i32;
        fn SecKeychainDelete(keychain: Ref) -> i32;
        fn SecKeychainCopyDefault(keychain: *mut Ref) -> i32;
        fn SecKeychainCopySearchList(list: *mut Ref) -> i32;
        fn SecKeychainGetPath(keychain: Ref, length: *mut u32, path: *mut c_char) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFRelease(value: Ref);
    }
    fn path_of(keychain: Ref) -> CString {
        let mut path = [0; 1024];
        let mut length = path.len() as u32;
        // SAFETY: `path` has `length` bytes, and the call ends it with a zero.
        unsafe {
            let status = SecKeychainGetPath(keychain, &mut length, path.as_mut_ptr());
            assert_eq!(status, 0);
            CStr::from_ptr(path.as_ptr()).into()
        }
    }
    /// The user's default keychain, then all those the system searches.
    fn users_keychains() -> Vec<CString> {
        let (mut default, mut list) = (null(), null());
        // SAFETY: both results are ours to release, and the list keeps its
        // members alive until then.
        unsafe {
            assert_eq!(SecKeychainCopyDefault(&mut default), 0);
            assert_eq!(SecKeychainCopySearchList(&mut list), 0);
            let mut paths = vec![path_of(default)];
            for i in 0..CFArrayGetCount(list) {
                paths.push(path_of(CFArrayGetValueAtIndex(list, i)));
            }
            CFRelease(default);
            CFRelease(list);
            paths
        }
    }
    fn with_keychain(path: &Path, act: unsafe extern "C" fn(Ref) -> i32) -> i32 {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut keychain = null();
        // SAFETY: `act` gets a keychain that was just opened.
        unsafe {
            assert_eq!(SecKeychainOpen(path.as_ptr(), &mut keychain), 0);
            let status = act(keychain);
            CFRelease(keychain);
            status
        }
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
            with_keychain(&self.path, SecKeychainDelete);
        }
    }

    // One test, because turning prompts off applies to the whole process.
    #[test]
    fn keychain_store_keeps_its_promises() {
        let _no_prompts = SecKeychain::disable_user_interaction().unwrap();
        let users = users_keychains();
        let temporary = Temporary::new();
        // Making the file left the user's own list and default alone.
        assert_eq!(users_keychains(), users);

        keeps_its_promises(&temporary.store());
        refuses_approval_keys(&temporary.store());

        // The key survives a restart.
        let id = key(KeyRole::Host);
        let public = temporary.store().create(&id).unwrap();
        let running = temporary.store();
        assert_eq!(running.public_key(&id), Ok(public));

        // Locked: an app that has read its key goes on, a new one is refused,
        // and neither gets a new identity.
        assert_eq!(with_keychain(&temporary.path, SecKeychainLock), 0);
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
        // It is listed all the same. Another app's item isn't.
        SecKeychain::open(&temporary.path)
            .unwrap()
            .add_generic_password("another.app", "device.other", b"theirs")
            .unwrap();
        assert_eq!(started.list(KeyRole::Device), Ok(vec![device.clone()]));
        assert_eq!(started.list(KeyRole::Host), Ok(vec![id.clone()]));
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
        assert_eq!(users_keychains(), users);
    }
}
#[test]
fn no_answer_in_time_is_a_no() {
    let (tell, told) = std::sync::mpsc::channel();
    let ask = |limit| answer_in_time(&told, Duration::from_millis(limit));
    assert_eq!(ask(10), Err(KeyError::Cancelled));
    tell.send(Ok(())).unwrap();
    assert_eq!(ask(10_000), Ok(()));
    tell.send(Err(KeyError::LockedOut)).unwrap();
    assert_eq!(ask(10_000), Err(KeyError::LockedOut));
    drop(tell);
    assert_eq!(ask(10_000), Err(KeyError::Unavailable(0)));
}
