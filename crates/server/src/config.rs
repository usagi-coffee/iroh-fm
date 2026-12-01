use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteOutput {
    Default,
    Named(String),
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub music_dir: PathBuf,
    pub remote_output: Option<RemoteOutput>,
}

impl ServerConfig {
    pub fn new(music_dir: impl Into<PathBuf>) -> Self {
        Self {
            music_dir: music_dir.into(),
            remote_output: None,
        }
    }
}
