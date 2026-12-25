use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Phone control is only available in debug builds of the Android app.")]
    Unsupported,
    #[error("Flare Desk's accessibility service is off. Turn it on under Settings > Accessibility > Flare Desk, then try again.")]
    ServiceNotEnabled,
    /// The caller's arguments were rejected before anything ran.
    #[error("{0}")]
    InvalidArgument(String),
    /// The phone refused or could not complete the action.
    #[error("{0}")]
    Failed(String),
    /// No answer in time. The service refuses calls that start late, but one
    /// already under way may still finish.
    #[error("The phone did not answer in time. The action may or may not have happened; read the screen to find out.")]
    TimedOut,
}
impl Error {
    /// Stable codes the Kotlin side uses in `invoke.reject`, and the webview
    /// can branch on.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Unsupported => "unsupported",
            Error::ServiceNotEnabled => "serviceNotEnabled",
            Error::InvalidArgument(_) => "invalid",
            Error::Failed(_) => "failed",
            Error::TimedOut => "timedOut",
        }
    }
}
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Error>;
