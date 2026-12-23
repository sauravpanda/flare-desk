use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Phone control is only available in the Android app.")]
    Unsupported,
    #[error("Flare Desk's accessibility service is off. Turn it on under Settings > Accessibility > Flare Desk, then try again.")]
    ServiceNotEnabled,
    /// The caller's arguments were rejected before anything ran.
    #[error("{0}")]
    InvalidArgument(String),
    /// The phone refused or could not complete the action.
    #[error("{0}")]
    Failed(String),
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
        }
    }
}
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Error>;
