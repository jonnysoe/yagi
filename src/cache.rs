use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::version::QtVersion;

const CACHE_FILE_NAME: &str = ".yagi-cache.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedModules {
    pub arch: String,
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetadataCache {
    pub versions: Vec<String>,
    pub modules_by_version: BTreeMap<String, CachedModules>,
}

impl MetadataCache {
    pub fn cache_path(install_root: &Path) -> PathBuf {
        install_root.join(CACHE_FILE_NAME)
    }

    pub fn load(install_root: &Path) -> Self {
        let path = Self::cache_path(install_root);
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self, install_root: &Path) -> std::io::Result<()> {
        fs::create_dir_all(install_root)?;
        let path = Self::cache_path(install_root);
        let json = serde_json::to_string_pretty(self)
            .map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    pub fn parsed_versions(&self) -> Vec<QtVersion> {
        let mut vers: Vec<QtVersion> = self
            .versions
            .iter()
            .filter_map(|s| s.parse::<QtVersion>().ok())
            .collect();
        vers.sort();
        vers.reverse();
        vers
    }

    /// Merges newly discovered versions (stopping at the newest known cached version)
    /// and returns `Some(sorted_all)` if any new versions were added.
    pub fn merge_newer_versions(&mut self, fetched_desc: &[QtVersion]) -> Option<Vec<QtVersion>> {
        let existing = self.parsed_versions();
        let known_latest = existing.first().cloned();
        let mut set: BTreeSet<QtVersion> = existing.into_iter().collect();
        let mut added = false;

        for v in fetched_desc {
            if let Some(ref latest) = known_latest {
                if v <= latest {
                    break;
                }
            }
            if set.insert(v.clone()) {
                added = true;
            }
        }

        if !added {
            return None;
        }

        let mut all: Vec<QtVersion> = set.into_iter().collect();
        all.sort();
        all.reverse();
        self.versions = all.iter().map(ToString::to_string).collect();
        Some(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_native_cache_and_stops_at_known_version() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = MetadataCache::default();
        let initial = vec![QtVersion::new(6, 8, 1), QtVersion::new(6, 8, 0)];
        assert!(cache.merge_newer_versions(&initial).is_some());
        cache.modules_by_version.insert(
            "6.8.1".to_string(),
            CachedModules {
                arch: "win64_msvc2022_64".to_string(),
                modules: vec!["qtcharts".to_string(), "qt5compat".to_string()],
            },
        );
        cache.save(dir.path()).unwrap();

        let mut loaded = MetadataCache::load(dir.path());
        assert_eq!(loaded.parsed_versions(), initial);
        assert_eq!(
            loaded.modules_by_version["6.8.1"].modules,
            vec!["qtcharts", "qt5compat"]
        );

        // No newer versions -> returns None immediately.
        assert!(loaded.merge_newer_versions(&initial).is_none());

        // Newer version 6.9.0 added, stops at 6.8.1.
        let with_new = vec![
            QtVersion::new(6, 9, 0),
            QtVersion::new(6, 8, 1),
            QtVersion::new(6, 8, 0),
        ];
        let merged = loaded.merge_newer_versions(&with_new).unwrap();
        assert_eq!(merged, with_new);
    }
}
