use super::*;
use crate::keys::{InMemory, Protection, PublicKey};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, Ordering},
};

/// A phone that is locked and unlocked as listed, one entry for each try.
#[derive(Clone, Default)]
struct Script(Arc<Mutex<State>>);
#[derive(Default)]
struct State {
    /// Whether it is locked before and after a try.
    looks: VecDeque<bool>,
    left: Vec<Duration>,
    let_go: u32,
}
impl Script {
    fn new(locked: &[bool]) -> Self {
        let looks = locked.iter().flat_map(|locked| [*locked, *locked]);
        Self(Arc::new(Mutex::new(State {
            looks: looks.collect(),
            ..State::default()
        })))
    }
}
impl Phone for Script {
    fn locked(&self) -> Option<bool> {
        self.0.lock().unwrap().looks.pop_front()
    }
    fn time_left(&self) -> Option<Duration> {
        let left = self.0.lock().unwrap().left.pop();
        Some(left.unwrap_or(Duration::from_secs(30)))
    }
    fn let_go(&mut self) {
        self.0.lock().unwrap().let_go += 1;
    }
}
/// Answers each try with the next result, and then signs.
#[derive(Default)]
struct Keys {
    keys: InMemory,
    results: Mutex<VecDeque<Signed>>,
    made: AtomicBool,
}
impl KeyStore for Keys {
    fn protection(&self) -> Protection {
        self.keys.protection()
    }
    fn create(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        self.made.store(true, Ordering::SeqCst);
        self.keys.create(id)
    }
    fn public_key(&self, id: &KeyId) -> Result<PublicKey, KeyError> {
        self.keys.public_key(id)
    }
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
        self.results.lock().unwrap().pop_front().unwrap_or(Ok(()))?;
        self.keys.sign(id, text, consent)
    }
    fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
        self.keys.delete(id)
    }
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        self.keys.list(role)
    }
}
const NO: Signed = Err(KeyError::Refused);

fn tried(locked: &[bool], results: &[Signed]) -> Report {
    let keys = Keys {
        results: Mutex::new(results.iter().copied().collect()),
        ..Keys::default()
    };
    let tries = locked.len() as u32;
    let report = run(&keys, Script::new(locked), Duration::ZERO, tries);
    assert!(keys.made.load(Ordering::SeqCst));
    assert_eq!(keys.list(KeyRole::Device), Ok(vec![]), "a key is left");
    report
}

#[test]
fn only_a_refusal_while_locked_and_a_signature_after_it_is_right() {
    use Verdict::*;
    let missing = Err(KeyError::Missing);
    for (locked, results, verdict, while_locked) in [
        (
            &[false, true, true, false][..],
            &[Ok(()), NO, NO][..],
            Refused,
            2,
        ),
        (&[false, true], &[Ok(()), NO], NotUnlocked, 1),
        (&[false, false], &[], NotLocked, 0),
        // It worked once while it was locked.
        (
            &[false, true, true, false],
            &[Ok(()), Ok(()), NO],
            Signed,
            2,
        ),
        // Missing would make the app believe that it has to pair again.
        (&[false, true, false], &[Ok(()), missing], Failed, 1),
        // Refused while the phone was unlocked.
        (&[false, true, false], &[NO, NO], Failed, 1),
        (&[false, true, false], &[Ok(()), NO, NO], Failed, 1),
    ] {
        let report = tried(locked, results);
        let found = (report.verdict, report.while_locked);
        assert_eq!(found, (verdict, while_locked), "{locked:?} {results:?}");
        assert_eq!(report.error.is_some(), verdict == Failed);
    }
}
#[test]
fn a_try_during_which_the_phone_was_locked_counts_for_neither_state() {
    let script = Script::default();
    script.0.lock().unwrap().looks = [false, true, true, true, false, false].into();
    let keys = Keys {
        results: Mutex::new([NO, NO, Ok(())].into()),
        ..Keys::default()
    };
    let report = run(&keys, script, Duration::ZERO, 9);
    let found = (report.verdict, report.while_locked, report.error);
    assert_eq!(found, (Verdict::Refused, 1, None));
}
#[test]
fn the_background_time_is_given_back_before_it_ends() {
    let script = Script::new(&[false, true]);
    script.0.lock().unwrap().left = vec![Duration::from_secs(4), Duration::from_secs(20)];
    run(&Keys::default(), script.clone(), Duration::ZERO, 2);
    // During the test, and in any case at its end.
    assert_eq!(script.0.lock().unwrap().let_go, 2);
}
