use thiserror::Error;

/// Errors produced by audio processing, local sidecar management, cloud STT/LLM,
/// model downloads, and privacy air-gap enforcement.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("privacy blocked: {0}")]
    PrivacyBlocked(String),

    #[error("audio error: {0}")]
    Audio(String),

    #[error("sidecar not found: {0}")]
    SidecarNotFound(String),

    #[error("sidecar startup failed: {0}")]
    SidecarStartup(String),

    #[error("model not found: {0}")]
    ModelNotFound(String),

    #[error("missing API key: {0}")]
    MissingApiKey(String),

    #[error("http error: {0}")]
    Http(String),

    #[error("invalid response: {0}")]
    InvalidResponse(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
