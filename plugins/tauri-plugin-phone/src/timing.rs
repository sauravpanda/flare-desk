//! Time limits for calls into the phone, so a stuck accessibility service
//! cannot hold the host.
use crate::error::{Error, Result};
use serde::Serialize;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How long a call may wait before it starts to act. The service refuses it
/// after that, so an action the host gave up on does not land later.
pub const START_LIMIT: Duration = Duration::from_secs(5);
/// How long it may then take, besides a gesture's own length.
#[cfg_attr(test, allow(dead_code))]
pub const WORK: Duration = Duration::from_secs(5);

/// A call's arguments with the wall-clock time after which it must not act.
/// Both sides run on the same device, so they share the clock.
#[derive(Serialize)]
pub struct Timed<T: Serialize> {
    #[serde(flatten)]
    args: T,
    #[serde(rename = "startByMs")]
    start_by_ms: u64,
}
impl<T: Serialize> Timed<T> {
    pub fn new(args: T) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            args,
            start_by_ms: (now + START_LIMIT).as_millis() as u64,
        }
    }
}

pub fn wait<T>(answer: &Receiver<T>, limit: Duration) -> Result<T> {
    answer.recv_timeout(limit).map_err(|e| match e {
        RecvTimeoutError::Timeout => Error::TimedOut,
        RecvTimeoutError::Disconnected => {
            Error::Failed("The phone command stopped unexpectedly.".into())
        }
    })
}
