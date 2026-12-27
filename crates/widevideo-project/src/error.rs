use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error(transparent)]
    Model(#[from] widevideo_core::ModelError),
    #[error("{0}")]
    Bridge(String),
    #[error("I/O error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("XML parse error: {0}")]
    Xml(String),
    #[error("project XML is not valid UTF-8: {0}")]
    Utf8(String),
    #[error("unexpected root element: expected <mlt>, found <{0}>")]
    UnexpectedRoot(String),
    #[error("project has no <mlt> root")]
    MissingRoot,
}

impl ProjectError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        ProjectError::Io {
            context: context.into(),
            source,
        }
    }

    pub fn for_path(path: &std::path::Path, source: std::io::Error) -> Self {
        ProjectError::io(path.display().to_string(), source)
    }

    pub fn path_buf(path: PathBuf) -> String {
        path.display().to_string()
    }
}
