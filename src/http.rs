use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

use crate::error::{Result, YagiError};

pub const DEFAULT_BASE_URL: &str = "https://download.qt.io";

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    max_retries: usize,
    backoff: Duration,
}

impl HttpClient {
    pub fn new(timeout_secs: f64) -> Result<Self> {
        let timeout = Duration::from_secs_f64(timeout_secs.max(1.0));
        let client = Client::builder()
            .connect_timeout(Duration::from_secs_f64(timeout_secs.clamp(1.0, 10.0)))
            .timeout(timeout)
            .user_agent(concat!("yagi/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| YagiError::Download {
                url: DEFAULT_BASE_URL.to_string(),
                message: e.to_string(),
            })?;
        Ok(Self {
            client,
            max_retries: 5,
            backoff: Duration::from_millis(150),
        })
    }

    pub fn get_text(&self, url: &str) -> Result<String> {
        let mut last_err = None;
        for attempt in 0..self.max_retries {
            if attempt > 0 {
                thread::sleep(self.backoff * attempt as u32);
            }
            match self.client.get(url).send() {
                Ok(resp) => {
                    if !resp.status().is_success() {
                        let status = resp.status();
                        // Do not retry 404s.
                        if status.as_u16() == 404 {
                            return Err(YagiError::Download {
                                url: url.to_string(),
                                message: format!("HTTP {status}"),
                            });
                        }
                        last_err = Some(YagiError::Download {
                            url: url.to_string(),
                            message: format!("HTTP {status}"),
                        });
                        continue;
                    }
                    return resp.text().map_err(|e| YagiError::Download {
                        url: url.to_string(),
                        message: e.to_string(),
                    });
                }
                Err(e) => {
                    last_err = Some(YagiError::Connection {
                        url: url.to_string(),
                        source: e,
                    });
                }
            }
        }
        Err(last_err.unwrap_or_else(|| YagiError::Download {
            url: url.to_string(),
            message: "Unknown error".to_string(),
        }))
    }

    pub fn get_sha256(&self, base_url: &str, rel_path: &str) -> Result<String> {
        let sha_url = join_url(base_url, &format!("{rel_path}.sha256"));
        let body = self.get_text(&sha_url).map_err(|e| YagiError::ChecksumDownload {
            url: sha_url.clone(),
            message: e.to_string(),
        })?;
        let token = body
            .split_whitespace()
            .next()
            .ok_or_else(|| YagiError::ChecksumDownload {
                url: sha_url,
                message: "Empty checksum response".to_string(),
            })?;
        Ok(token.to_ascii_lowercase())
    }

    pub fn download_file(&self, url: &str, dest: &Path, expected_sha256: Option<&str>) -> Result<()> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| YagiError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }

        let mut last_err = None;
        for attempt in 0..self.max_retries {
            if attempt > 0 {
                thread::sleep(self.backoff * attempt as u32);
            }
            match self.download_once(url, dest, expected_sha256) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| YagiError::Download {
            url: url.to_string(),
            message: "Download failed".to_string(),
        }))
    }

    fn download_once(&self, url: &str, dest: &Path, expected_sha256: Option<&str>) -> Result<()> {
        let mut resp = self
            .client
            .get(url)
            .send()
            .map_err(|e| YagiError::Connection {
                url: url.to_string(),
                source: e,
            })?;
        if !resp.status().is_success() {
            return Err(YagiError::Download {
                url: url.to_string(),
                message: format!("HTTP {}", resp.status()),
            });
        }

        let mut file = File::create(dest).map_err(|e| YagiError::Io {
            path: dest.to_path_buf(),
            source: e,
        })?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = resp.read(&mut buf).map_err(|e| YagiError::Download {
                url: url.to_string(),
                message: e.to_string(),
            })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| YagiError::Io {
                path: dest.to_path_buf(),
                source: e,
            })?;
        }
        file.flush().map_err(|e| YagiError::Io {
            path: dest.to_path_buf(),
            source: e,
        })?;

        if let Some(expected) = expected_sha256 {
            let actual = hex::encode(hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = std::fs::remove_file(dest);
                return Err(YagiError::ChecksumMismatch {
                    file: dest.display().to_string(),
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
        Ok(())
    }
}

pub fn join_url(base: &str, path: &str) -> String {
    let b = base.trim_end_matches('/');
    let p = path.trim_start_matches('/');
    format!("{b}/{p}")
}
