use std::path::PathBuf;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, YagiError>;

#[derive(Debug, Error)]
pub enum YagiError {
    #[error("Invalid CLI input: {0}")]
    CliInput(String),

    #[error("Failed to connect to {url}: {source}")]
    Connection {
        url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("Failed to download {url}: {message}")]
    Download { url: String, message: String },

    #[error("Checksum mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("Failed to download checksum for {url}: {message}")]
    ChecksumDownload { url: String, message: String },

    #[error("Failed to list archive metadata: {0}")]
    ArchiveList(String),

    #[error("No package found: {0}")]
    NoPackageFound(String),

    #[error("Failed to extract {archive} to {dest}: {message}")]
    Extraction {
        archive: PathBuf,
        dest: PathBuf,
        message: String,
    },

    #[error("Updater error: {0}")]
    Updater(String),

    #[error("Disk access error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("XML parse error: {0}")]
    Xml(#[from] roxmltree::Error),
}
