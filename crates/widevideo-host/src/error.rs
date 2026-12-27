use widevideo_core::EngineError;
use widevideo_project::ProjectError;

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("I/O error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("journal error: {0}")]
    Journal(String),
    #[error("session error: {0}")]
    Session(String),
    #[error("render error: {0}")]
    Render(String),
    #[error("render cancelled: {0}")]
    RenderCancelled(String),
    #[error("media error: {0}")]
    Media(String),
}

impl HostError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        HostError::Io {
            context: context.into(),
            source,
        }
    }
}
