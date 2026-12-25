//! Where this device's signing keys live. Callers name a key and ask for a
//! signature; no call returns a private key, and none makes a new key because
//! an old one is missing. The design is in docs/device-pairing.md.
//!
//! Every key is ECDSA P-256, the one curve the Secure Enclave has. Signatures
//! and public keys have the form `remote.rs` verifies.
//!
//! A call can wait on the user (a keychain prompt, Face ID), so async code must
//! make it from a blocking thread.
use crate::remote::AuthError;
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING},
};
use std::fmt;

/// An uncompressed P-256 point.
pub type PublicKey = [u8; 65];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyRole {
    /// A laptop's identity, which its phones pin.
    Host,
    /// A phone's identity, which signs its requests.
    Device,
    /// A phone's key for approving an action. The user must be present for
    /// every single use.
    Approval,
}
/// Names one key. The name tells apart the keys for several laptops, and the
/// old and new key while one is being replaced.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyId {
    role: KeyRole,
    name: String,
}
impl KeyId {
    /// The name becomes part of a keychain account or file name, so it is
    /// limited to letters, digits and dashes.
    pub fn new(role: KeyRole, name: &str) -> Result<Self, KeyError> {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        if name.is_empty() || name.len() > 64 || !name.bytes().all(plain) {
            return Err(KeyError::WrongUse);
        }
        Ok(Self {
            role,
            name: name.into(),
        })
    }
    pub fn role(&self) -> KeyRole {
        self.role
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The key that `label` made this text for, if it is one with this role.
    fn labelled(label: &str, role: KeyRole) -> Option<Self> {
        let id = Self::new(role, label.split_once('.')?.1).ok()?;
        (id.label() == label).then_some(id)
    }
    /// One text per key: the role never contains a dot, and neither can a name.
    fn label(&self) -> String {
        let role = match self.role {
            KeyRole::Host => "host",
            KeyRole::Device => "device",
            KeyRole::Approval => "approval",
        };
        format!("{role}.{}", self.name)
    }
}
/// How a signature is asked for. It has to match the key's role, so a caller
/// can't use an approval key without telling the user what for, or make a
/// prompt appear for a key that has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent<'a> {
    /// No question to the user: `Host` and `Device` keys.
    NotNeeded,
    /// The system shows this text and asks for Face ID or the passcode, once
    /// per signature: `Approval` keys. Written by the host, never by a page.
    Ask(&'a str),
}
/// What protects the keys, for the interface to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// The Secure Enclave: a key can't leave the device.
    Hardware,
    /// The system's keychain.
    Keychain,
    /// A plain file. Simulator and debug builds only.
    Software,
    /// Keys can't be kept on this platform yet.
    None,
}
/// Why a key can't be used. None of these is a reason to make a new key: to
/// every paired device, that would look like an impostor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyError {
    /// There is no such key. Whether there should be one is for the caller to
    /// know, from what it has stored about pairing.
    Missing,
    /// Creating a key that is already there. The existing one is unchanged.
    Exists,
    /// The user or the system said no, or the keychain is locked.
    Refused,
    /// Something is stored under this name, but it is not a usable key.
    Damaged,
    /// The key's role and the request don't go together, or the name or the
    /// text to sign is malformed.
    WrongUse,
    /// This store can't protect a key of this kind.
    Unsupported,
    /// Any other system error, with its status code.
    Unavailable(i32),
}
impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "This device's key for phone access is missing.",
            Self::Exists => "This device already has a key for phone access.",
            Self::Refused => "Flare Desk wasn't allowed to use its key for phone access.",
            Self::Damaged => "This device's key for phone access is damaged.",
            Self::WrongUse => "The key for phone access can't be used this way.",
            Self::Unsupported => "This device can't store keys for phone access.",
            Self::Unavailable(code) => {
                return write!(f, "The key for phone access is unavailable (error {code}).")
            }
        })
    }
}
impl std::error::Error for KeyError {}
/// So a key can be handed to the signing functions in `remote.rs`.
impl From<AuthError> for KeyError {
    fn from(_: AuthError) -> Self {
        Self::WrongUse
    }
}

pub trait KeyStore: Send + Sync {
    fn protection(&self) -> Protection;
    /// Makes a key and returns its public half. The only call that ever makes
    /// one; it fails with `Exists` rather than replace a key.
    fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError>;
    /// Never asks the user to be present, whatever the role.
    fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError>;
    /// Signs `text` (which is hashed here) as ASN.1 DER.
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError>;
    /// Removes a key. Removing one that isn't there succeeds, so a removal
    /// that was cut short can be repeated.
    fn delete(&self, id: &KeyId) -> Result<(), KeyError>;
    /// The keys with this role, also those that turn out to be damaged. Never
    /// asks the user for anything.
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError>;
}
/// Every store calls this before it touches a key.
fn check_consent(id: &KeyId, consent: Consent) -> Result<(), KeyError> {
    match (id.role, consent) {
        (KeyRole::Approval, Consent::Ask(reason)) if !reason.trim().is_empty() => Ok(()),
        (KeyRole::Host | KeyRole::Device, Consent::NotNeeded) => Ok(()),
        _ => Err(KeyError::WrongUse),
    }
}
/// A store that can't ask for the user must not hold a key that promises it.
fn without_presence(id: &KeyId) -> Result<(), KeyError> {
    match id.role {
        KeyRole::Approval => Err(KeyError::Unsupported),
        KeyRole::Host | KeyRole::Device => Ok(()),
    }
}

/// A private key in memory. Its bytes leave only through `stored`, and it has
/// no `Debug` or `Serialize`, so it can't be logged or sent by accident.
struct SoftKey(EcdsaKeyPair);
impl SoftKey {
    /// A new key and the bytes to store for it.
    fn generate() -> Result<(Self, Vec<u8>), KeyError> {
        let random = SystemRandom::new();
        let stored = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random)
            .map_err(|_| KeyError::Unavailable(0))?;
        let stored = stored.as_ref().to_vec();
        Ok((Self::read(&stored)?, stored))
    }
    fn read(stored: &[u8]) -> Result<Self, KeyError> {
        EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_ASN1_SIGNING,
            stored,
            &SystemRandom::new(),
        )
        .map(Self)
        .map_err(|_| KeyError::Damaged)
    }
    fn public(&self) -> Result<PublicKey, KeyError> {
        let point = self.0.public_key().as_ref();
        point.try_into().map_err(|_| KeyError::Damaged)
    }
    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.0
            .sign(&SystemRandom::new(), text)
            .map(|signature| signature.as_ref().to_vec())
            .map_err(|_| KeyError::Unavailable(0))
    }
}

/// The store this build uses for real. Tests can't call it, so they can't reach
/// the user's keychain. `identifier` is the app's, which keeps a test copy of
/// the app apart from the installed one.
#[cfg(not(test))]
pub fn platform(identifier: &str, data: &std::path::Path) -> std::sync::Arc<dyn KeyStore> {
    let _ = (identifier, data);
    #[cfg(target_os = "macos")]
    return std::sync::Arc::new(keychain::Keychain::login(identifier));
    #[cfg(all(target_os = "ios", target_abi = "sim"))]
    return std::sync::Arc::new(Software::new(data));
    #[cfg(all(target_os = "ios", not(target_abi = "sim")))]
    return std::sync::Arc::new(enclave::Enclave::new(identifier));
    // Android, Windows and Linux get their own stores later.
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    return std::sync::Arc::new(NoStore);
}
/// Refuses everything, where no safe place for a key exists yet.
#[derive(Debug)]
pub struct NoStore;
impl KeyStore for NoStore {
    fn protection(&self) -> Protection {
        Protection::None
    }
    fn create(&self, _: &KeyId) -> Result<PublicKey, KeyError> {
        Err(KeyError::Unsupported)
    }
    fn public_key(&self, _: &KeyId) -> Result<PublicKey, KeyError> {
        Err(KeyError::Unsupported)
    }
    fn sign(&self, _: &KeyId, _: &[u8], _: Consent) -> Result<Vec<u8>, KeyError> {
        Err(KeyError::Unsupported)
    }
    fn delete(&self, _: &KeyId) -> Result<(), KeyError> {
        Err(KeyError::Unsupported)
    }
    fn list(&self, _: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        Err(KeyError::Unsupported)
    }
}

/// The macOS login keychain. The system lets the app that made an item read it,
/// and asks the user before another app may.
#[cfg(target_os = "macos")]
mod keychain {
    use super::*;
    use security_framework::{
        base::Error,
        item::{ItemClass, ItemSearchOptions, Limit},
        os::macos::keychain::SecKeychain,
    };
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    pub struct Keychain {
        service: String,
        open: Box<dyn Fn() -> Result<SecKeychain, Error> + Send + Sync>,
        // Read once per run: the laptop signs a greeting for anyone who can
        // reach it, and those must not each become a keychain request. The
        // lock is held while reading, so there is at most one prompt.
        loaded: Mutex<HashMap<KeyId, Arc<SoftKey>>>,
    }
    impl fmt::Debug for Keychain {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Keychain")
                .field("service", &self.service)
                .finish_non_exhaustive()
        }
    }
    impl Keychain {
        /// The user's default keychain, which is the login keychain unless
        /// they changed it. Nothing is opened until a key is needed.
        #[cfg(not(test))]
        pub fn login(identifier: &str) -> Self {
            Self::within(identifier, SecKeychain::default)
        }
        pub(super) fn within(
            identifier: &str,
            open: impl Fn() -> Result<SecKeychain, Error> + Send + Sync + 'static,
        ) -> Self {
            Self {
                service: format!("{identifier}.phone-access"),
                open: Box::new(open),
                loaded: Mutex::default(),
            }
        }
        fn load(&self, id: &KeyId) -> Result<Arc<SoftKey>, KeyError> {
            without_presence(id)?;
            let mut loaded = self.loaded.lock().unwrap();
            if let Some(key) = loaded.get(id) {
                return Ok(key.clone());
            }
            let keychain = (self.open)().map_err(error)?;
            let (stored, _) = keychain
                .find_generic_password(&self.service, &id.label())
                .map_err(error)?;
            let key = Arc::new(SoftKey::read(&stored)?);
            loaded.insert(id.clone(), key.clone());
            Ok(key)
        }
    }
    impl KeyStore for Keychain {
        fn protection(&self) -> Protection {
            Protection::Keychain
        }
        fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
            without_presence(id)?;
            let mut loaded = self.loaded.lock().unwrap();
            let (key, stored) = SoftKey::generate()?;
            // Adding fails when the item exists. Setting would replace it.
            (self.open)()
                .and_then(|k| k.add_generic_password(&self.service, &id.label(), &stored))
                .map_err(error)?;
            let public = key.public()?;
            loaded.insert(id.clone(), Arc::new(key));
            Ok(public)
        }
        fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
            self.load(id)?.public()
        }
        fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
            check_consent(id, consent)?;
            self.load(id)?.sign(text)
        }
        fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
            without_presence(id)?;
            let mut loaded = self.loaded.lock().unwrap();
            loaded.remove(id);
            let keychain = (self.open)().map_err(error)?;
            let find = || keychain.find_generic_password(&self.service, &id.label());
            match find() {
                Ok((_, item)) => item.delete(),
                Err(e) if error(e) == KeyError::Missing => return Ok(()),
                Err(e) => return Err(error(e)),
            }
            // The system call reports nothing useful, so look again.
            match find().map_err(error) {
                Err(KeyError::Missing) => Ok(()),
                Err(other) => Err(other),
                Ok(_) => Err(KeyError::Refused),
            }
        }
        fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
            let keychain = (self.open)().map_err(error)?;
            // Only what the items are called, which the system gives out
            // without a question.
            let found = ItemSearchOptions::new()
                .keychains(&[keychain])
                .class(ItemClass::generic_password())
                .service(&self.service)
                .load_attributes(true)
                .limit(Limit::All)
                .search();
            let found = match found.map_err(error) {
                Err(KeyError::Missing) => return Ok(Vec::new()),
                other => other?,
            };
            let accounts = found
                .iter()
                .filter_map(|item| item.simplify_dict()?.remove("acct"));
            Ok(accounts
                .filter_map(|account| KeyId::labelled(&account, role))
                .collect())
        }
    }
    fn error(error: Error) -> KeyError {
        apple_error(error.code())
    }
}
/// What a status code of Apple's Security framework means here.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_error(code: i32) -> KeyError {
    match code {
        -25300 => KeyError::Missing, // errSecItemNotFound
        -25299 => KeyError::Exists,  // errSecDuplicateItem
        // errSecUserCanceled, errSecAuthFailed, errSecInteractionNotAllowed,
        // errSecInteractionRequired, errSecNoAccessForItem
        -128 | -25293 | -25308 | -25315 | -25243 => KeyError::Refused,
        code => KeyError::Unavailable(code),
    }
}

/// An iPhone's Secure Enclave. The chip makes the key and signs with it, and
/// nothing can read it out. The system allows its use only while the phone is
/// unlocked, and doesn't move it to another phone. Approval keys also need the
/// user to be present for each use, which comes with approving.
#[cfg(all(target_os = "ios", not(target_abi = "sim")))]
mod enclave {
    use super::*;
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::CFDictionary,
        number::CFNumber,
        string::{CFString, CFStringRef},
    };
    use security_framework::{
        access_control::{ProtectionMode, SecAccessControl},
        base::Error,
        item::{ItemClass, ItemSearchOptions, KeyClass, Limit, Reference, SearchResult},
        key::{Algorithm, SecKey},
    };
    use security_framework_sys::{access_control::kSecAccessControlPrivateKeyUsage, item::*};
    use std::sync::Mutex;

    #[derive(Debug)]
    pub struct Enclave {
        service: String,
        /// The system would let two keys have one name, so looking for a key
        /// and making it are one step.
        making: Mutex<()>,
    }
    impl Enclave {
        pub fn new(identifier: &str) -> Self {
            Self {
                service: format!("{identifier}.phone-access."),
                making: Mutex::default(),
            }
        }
        fn label(&self, id: &KeyId) -> String {
            format!("{}{}", self.service, id.label())
        }
        fn search(&self) -> ItemSearchOptions {
            let mut search = ItemSearchOptions::new();
            search
                .class(ItemClass::key())
                .key_class(KeyClass::private());
            search
        }
        fn load(&self, id: &KeyId) -> Result<SecKey, KeyError> {
            without_presence(id)?;
            // A deliberate mistake, to show that CI's ios job fails: Security has no
            // such function. Removed in the next commit.
            extern "C" {
                fn SecKeyIsInEnclave() -> bool;
            }
            if !unsafe { SecKeyIsInEnclave() } {
                return Err(KeyError::Unsupported);
            }
            let mut search = self.search();
            search.label(&self.label(id)).load_refs(true).limit(1);
            let found = search.search().map_err(error)?.pop();
            match found {
                Some(SearchResult::Ref(Reference::Key(key))) => Ok(key),
                Some(_) => Err(KeyError::Damaged),
                None => Err(KeyError::Missing),
            }
        }
    }
    impl KeyStore for Enclave {
        fn protection(&self) -> Protection {
            Protection::Hardware
        }
        fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
            without_presence(id)?;
            let _making = self.making.lock().unwrap();
            match self.load(id) {
                Err(KeyError::Missing) => {}
                Ok(_) => return Err(KeyError::Exists),
                Err(other) => return Err(other),
            }
            let access = SecAccessControl::create_with_protection(
                Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
                kSecAccessControlPrivateKeyUsage,
            );
            let options = options(&self.label(id), &access.map_err(error)?);
            // The crate's own `GenerateKeyOptions` leaves out the attributes of
            // the private key on iOS: the key would be neither stored nor
            // protected.
            #[allow(deprecated)]
            let key = SecKey::generate(options);
            public(&key.map_err(|e| apple_error(e.code() as i32))?)
        }
        fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
            public(&self.load(id)?)
        }
        fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
            check_consent(id, consent)?;
            self.load(id)?
                .create_signature(Algorithm::ECDSASignatureMessageX962SHA256, text)
                .map_err(|e| apple_error(e.code() as i32))
        }
        fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
            without_presence(id)?;
            let mut search = self.search();
            match search.label(&self.label(id)).delete().map_err(error) {
                Err(KeyError::Missing) => Ok(()),
                other => other,
            }
        }
        fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
            let mut search = self.search();
            search.load_attributes(true).limit(Limit::All);
            let found = match search.search().map_err(error) {
                Err(KeyError::Missing) => return Ok(Vec::new()),
                other => other?,
            };
            let labels = found
                .iter()
                .filter_map(|item| item.simplify_dict()?.remove("labl"));
            Ok(labels
                .filter_map(|label| KeyId::labelled(label.strip_prefix(&self.service)?, role))
                .collect())
        }
    }
    /// A key that the Secure Enclave makes and the system stores.
    fn options(label: &str, access: &SecAccessControl) -> CFDictionary {
        // SAFETY: these are constants of the framework.
        let name = |name: CFStringRef| unsafe { CFString::wrap_under_get_rule(name) };
        unsafe {
            let private = CFDictionary::<CFString, CFType>::from_CFType_pairs(&[
                (
                    name(kSecAttrIsPermanent),
                    CFBoolean::true_value().as_CFType(),
                ),
                (name(kSecAttrAccessControl), access.as_CFType()),
                (name(kSecAttrLabel), CFString::new(label).as_CFType()),
            ]);
            CFDictionary::<CFString, CFType>::from_CFType_pairs(&[
                (
                    name(kSecAttrKeyType),
                    name(kSecAttrKeyTypeECSECPrimeRandom).as_CFType(),
                ),
                (name(kSecAttrKeySizeInBits), CFNumber::from(256).as_CFType()),
                (
                    name(kSecAttrTokenID),
                    name(kSecAttrTokenIDSecureEnclave).as_CFType(),
                ),
                (name(kSecPrivateKeyAttrs), private.as_CFType()),
            ])
            .into_untyped()
        }
    }
    fn public(key: &SecKey) -> Result<PublicKey, KeyError> {
        let point = key
            .public_key()
            .and_then(|key| key.external_representation());
        let point = point.ok_or(KeyError::Damaged)?;
        point.bytes().try_into().map_err(|_| KeyError::Damaged)
    }
    fn error(error: Error) -> KeyError {
        apple_error(error.code())
    }
}

/// Keys in plain files, for the Simulator and for debug builds. In any other
/// build this type does not exist, so nothing can select it.
#[cfg(any(debug_assertions, all(target_os = "ios", target_abi = "sim")))]
#[derive(Debug)]
pub struct Software {
    folder: std::path::PathBuf,
}
#[cfg(any(debug_assertions, all(target_os = "ios", target_abi = "sim")))]
impl Software {
    pub fn new(data: &std::path::Path) -> Self {
        Self {
            folder: data.join("software-keys"),
        }
    }
    fn path(&self, id: &KeyId) -> std::path::PathBuf {
        self.folder.join(id.label())
    }
    fn load(&self, id: &KeyId) -> Result<SoftKey, KeyError> {
        without_presence(id)?;
        SoftKey::read(&std::fs::read(self.path(id)).map_err(Self::error)?)
    }
    fn error(error: std::io::Error) -> KeyError {
        use std::io::ErrorKind::*;
        match error.kind() {
            NotFound => KeyError::Missing,
            AlreadyExists => KeyError::Exists,
            PermissionDenied => KeyError::Refused,
            _ => KeyError::Unavailable(error.raw_os_error().unwrap_or(0)),
        }
    }
}
#[cfg(any(debug_assertions, all(target_os = "ios", target_abi = "sim")))]
impl KeyStore for Software {
    fn protection(&self) -> Protection {
        Protection::Software
    }
    fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        use std::io::Write;
        without_presence(id)?;
        let (key, stored) = SoftKey::generate()?;
        std::fs::create_dir_all(&self.folder).map_err(Self::error)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(self.path(id)).map_err(Self::error)?;
        file.write_all(&stored)
            .and_then(|()| file.sync_all())
            .map_err(Self::error)?;
        key.public()
    }
    fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        self.load(id)?.public()
    }
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
        check_consent(id, consent)?;
        self.load(id)?.sign(text)
    }
    fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
        without_presence(id)?;
        match std::fs::remove_file(self.path(id)).map_err(Self::error) {
            Err(KeyError::Missing) => Ok(()),
            other => other,
        }
    }
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        let files = match std::fs::read_dir(&self.folder).map_err(Self::error) {
            Err(KeyError::Missing) => return Ok(Vec::new()),
            other => other?,
        };
        let mut found = Vec::new();
        for file in files {
            let name = file.map_err(Self::error)?.file_name();
            found.extend(name.to_str().and_then(|name| KeyId::labelled(name, role)));
        }
        Ok(found)
    }
}

/// Keys that last as long as the value, for tests. It stands in for a phone's
/// hardware too: it holds approval keys and records each question to the user.
#[cfg(test)]
#[derive(Default)]
pub struct InMemory {
    keys: std::sync::Mutex<std::collections::HashMap<KeyId, SoftKey>>,
    /// Every text the user was asked to agree to.
    pub asked: std::sync::Mutex<Vec<String>>,
    /// The user says no.
    pub refuse: std::sync::atomic::AtomicBool,
}
#[cfg(test)]
impl KeyStore for InMemory {
    fn protection(&self) -> Protection {
        Protection::Hardware
    }
    fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        let mut keys = self.keys.lock().unwrap();
        if keys.contains_key(id) {
            return Err(KeyError::Exists);
        }
        let (key, _) = SoftKey::generate()?;
        let public = key.public()?;
        keys.insert(id.clone(), key);
        Ok(public)
    }
    fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        let keys = self.keys.lock().unwrap();
        keys.get(id).ok_or(KeyError::Missing)?.public()
    }
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
        check_consent(id, consent)?;
        let keys = self.keys.lock().unwrap();
        let key = keys.get(id).ok_or(KeyError::Missing)?;
        if let Consent::Ask(reason) = consent {
            self.asked.lock().unwrap().push(reason.into());
            if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(KeyError::Refused);
            }
        }
        key.sign(text)
    }
    fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
        self.keys.lock().unwrap().remove(id);
        Ok(())
    }
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        let keys = self.keys.lock().unwrap();
        Ok(keys.keys().filter(|id| id.role == role).cloned().collect())
    }
}
#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
