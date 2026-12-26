use super::*;
use crate::keys::{InMemory, Protection, PublicKey};

/// One key for approving that is in use, and what must be left after a test.
fn phone() -> (InMemory, KeyId, PublicKey) {
    let keys = InMemory::default();
    let real = KeyId::new(KeyRole::Approval, "real").unwrap();
    let public = keys.create(&real).unwrap();
    (keys, real, public)
}
fn only_the_real_key_is_left(keys: &dyn KeyStore, real: &KeyId, public: PublicKey) {
    assert_eq!(keys.list(KeyRole::Approval), Ok(vec![real.clone()]));
    assert_eq!(keys.public_key(real), Ok(public));
}

#[test]
fn a_key_is_made_used_once_and_deleted() {
    let (keys, real, public) = phone();
    let two = || keys.list(KeyRole::Approval).unwrap().len() == 2;
    assert_eq!(run(&keys, two), Ok(()));
    assert_eq!(*keys.asked.lock().unwrap(), [REASON]);
    only_the_real_key_is_left(&keys, &real, public);
}
#[test]
fn no_key_is_left_whatever_the_user_answers() {
    let (keys, real, public) = phone();
    let closed = Err(KeyError::Cancelled.to_string());
    assert_eq!(run(&keys, || false), closed);
    assert!(keys.asked.lock().unwrap().is_empty());
    for error in [
        KeyError::Cancelled,
        KeyError::LockedOut,
        KeyError::NoPasscode,
    ] {
        *keys.refuse.lock().unwrap() = Some(error);
        assert_eq!(run(&keys, || true), Err(error.to_string()));
    }
    only_the_real_key_is_left(&keys, &real, public);
}

/// Signs another text, or doesn't delete.
struct Broken {
    keys: InMemory,
    deletes: bool,
}
impl KeyStore for Broken {
    fn protection(&self) -> Protection {
        self.keys.protection()
    }
    fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        self.keys.create(id)
    }
    fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        self.keys.public_key(id)
    }
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
        let text = if self.deletes { b"another" } else { text };
        self.keys.sign(id, text, consent)
    }
    fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
        if self.deletes {
            self.keys.delete(id)?;
        }
        Ok(())
    }
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        self.keys.list(role)
    }
}
#[test]
fn a_wrong_signature_or_a_key_that_stays_is_reported() {
    for (deletes, problem) in [(true, "doesn't fit"), (false, "still there")] {
        let keys = InMemory::default();
        let result = run(&Broken { keys, deletes }, || true);
        assert!(result.unwrap_err().contains(problem));
    }
}
