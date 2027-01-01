use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel::unbounded;
use regex::Regex;

use crate::archives::QtPackage;
use crate::error::{Result, YagiError};
use crate::http::{HttpClient, join_url};
use crate::log::Logger;
use crate::win::nproc;

#[derive(Debug, Clone)]
pub enum InstallProgress {
    Downloading {
        completed: usize,
        total: usize,
        package: String,
    },
    Extracting {
        completed: usize,
        total: usize,
        package: String,
    },
    Patching,
    Finished {
        elapsed_secs: f64,
    },
}

pub type ProgressCallback = Arc<dyn Fn(InstallProgress) + Send + Sync>;

const INSTALLED_MANIFEST_FILE: &str = ".yagi-installed";

fn load_installed_manifest(base_dir: &Path) -> HashSet<String> {
    let path = base_dir.join(INSTALLED_MANIFEST_FILE);
    fs::read_to_string(path)
        .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

fn record_installed_package(base_dir: &Path, archive_path: &str, manifest_lock: &Mutex<()>) {
    let Ok(_guard) = manifest_lock.lock() else {
        return;
    };
    let path = base_dir.join(INSTALLED_MANIFEST_FILE);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{archive_path}");
    }
}

fn dir_contains_matching_entry(dir: &Path, needle_lower: &str, ext_filter: Option<&str>) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some(ext) = ext_filter {
            if entry.path().extension().and_then(|e| e.to_str()) != Some(ext) {
                continue;
            }
        }
        if name_str.to_ascii_lowercase().contains(needle_lower) {
            return true;
        }
    }
    false
}

pub fn is_package_installed(
    pkg: &QtPackage,
    qt_prefix: Option<&Path>,
    manifest: &HashSet<String>,
) -> bool {
    if manifest.contains(&pkg.archive_path) {
        return true;
    }
    let Some(prefix) = qt_prefix else {
        return false;
    };
    if !prefix.is_dir() {
        return false;
    }
    let name_lower = pkg.name.to_ascii_lowercase();
    match name_lower.as_str() {
        "qtbase" => {
            prefix.join("bin").join("qmake.exe").is_file()
                || prefix.join("bin").join("Qt6Core.dll").is_file()
                || prefix.join("bin").join("Qt5Core.dll").is_file()
        }
        "d3dcompiler_47" => prefix.join("bin").join("d3dcompiler_47.dll").is_file(),
        "opengl32sw" => prefix.join("bin").join("opengl32sw.dll").is_file(),
        "qttranslations" => fs::read_dir(prefix.join("translations"))
            .map(|mut d| d.next().is_some())
            .unwrap_or(false),
        other => {
            let suffix = other.strip_prefix("qt").unwrap_or(other);
            if suffix.is_empty() {
                return false;
            }
            dir_contains_matching_entry(&prefix.join("modules"), suffix, Some("json"))
                || dir_contains_matching_entry(&prefix.join("lib").join("cmake"), suffix, None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_installer(
    packages: &[QtPackage],
    base_dir: &Path,
    qt_prefix: Option<&Path>,
    archive_dest: &Path,
    keep: bool,
    dry_run: bool,
    http: &HttpClient,
    logger: &Logger,
    progress: Option<ProgressCallback>,
) -> Result<()> {
    let manifest = load_installed_manifest(base_dir);
    let mut pending = Vec::with_capacity(packages.len());
    for pkg in packages {
        if is_package_installed(pkg, qt_prefix, &manifest) {
            logger.info(format!("Skipping {} (already installed)", pkg.archive));
        } else {
            pending.push(pkg.clone());
        }
    }

    if pending.is_empty() {
        logger.info("All requested packages are already installed.");
        if let Some(ref cb) = progress {
            cb(InstallProgress::Finished { elapsed_secs: 0.0 });
        }
        return Ok(());
    }

    if dry_run {
        logger.info("DRY RUN: Would download and install the following:");
        let size_re = Regex::new(r"Size: ([^,]+)").expect("valid size regex");
        for arc in &pending {
            let mut line = format!("  - {}: {}", arc.name, arc.archive_path);
            if let Some(caps) = size_re.captures(&arc.package_desc) {
                line.push_str(&format!(" ({})", &caps[1]));
            }
            if !arc.archive_install_path.trim().is_empty() {
                line.push_str(&format!(" -> {}", arc.archive_install_path));
            }
            logger.info(line);
        }
        logger.info(format!("Total packages: {}", pending.len()));
        return Ok(());
    }

    std::fs::create_dir_all(base_dir).map_err(|e| YagiError::Io {
        path: base_dir.to_path_buf(),
        source: e,
    })?;
    std::fs::create_dir_all(archive_dest).map_err(|e| YagiError::Io {
        path: archive_dest.to_path_buf(),
        source: e,
    })?;

    let total = pending.len();
    let workers = nproc().min(total).max(1);
    let overall_start = Instant::now();

    // Phase 1: Multi-threaded download pool (`nproc` workers, shared work queue,
    // each individual package downloaded single-threaded).
    let (dl_tx, dl_rx) = unbounded::<QtPackage>();
    for pkg in &pending {
        let _ = dl_tx.send(pkg.clone());
    }
    drop(dl_tx);

    let dl_completed = Arc::new(AtomicUsize::new(0));
    let downloaded_items: Arc<Mutex<Vec<(QtPackage, PathBuf)>>> = Arc::new(Mutex::new(Vec::with_capacity(total)));
    let first_error: Arc<Mutex<Option<YagiError>>> = Arc::new(Mutex::new(None));

    if let Some(ref cb) = progress {
        cb(InstallProgress::Downloading {
            completed: 0,
            total,
            package: String::new(),
        });
    }

    std::thread::scope(|s| {
        for _ in 0..workers {
            let rx = dl_rx.clone();
            let http = http.clone();
            let logger = logger.clone();
            let dl_completed = Arc::clone(&dl_completed);
            let downloaded_items = Arc::clone(&downloaded_items);
            let first_error = Arc::clone(&first_error);
            let progress = progress.clone();

            s.spawn(move || {
                while let Ok(pkg) = rx.recv() {
                    if first_error.lock().is_ok_and(|g| g.is_some()) {
                        break;
                    }
                    let url = join_url(&pkg.base_url, &pkg.archive_path);
                    let dest = archive_dest.join(&pkg.archive);
                    logger.info(format!("Downloading {}...", pkg.archive));

                    let sha = match http.get_sha256(&pkg.base_url, &pkg.archive_path) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            logger.warn(format!(
                                "Failed to download checksum for '{}': {e}",
                                pkg.archive_path
                            ));
                            None
                        }
                    };

                    match http.download_file(&url, &dest, sha.as_deref()) {
                        Ok(()) => {
                            let done = dl_completed.fetch_add(1, Ordering::SeqCst) + 1;
                            if let Ok(mut list) = downloaded_items.lock() {
                                list.push((pkg.clone(), dest));
                            }
                            if let Some(ref cb) = progress {
                                cb(InstallProgress::Downloading {
                                    completed: done,
                                    total,
                                    package: pkg.archive.clone(),
                                });
                            }
                        }
                        Err(e) => {
                            if let Ok(mut err_guard) = first_error.lock() {
                                if err_guard.is_none() {
                                    *err_guard = Some(e);
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_error.lock().ok().and_then(|mut g| g.take()) {
        return Err(err);
    }

    // Phase 2: Multi-threaded extraction pool (`nproc` workers, shared work queue).
    let items = downloaded_items
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let (ex_tx, ex_rx) = unbounded::<(QtPackage, PathBuf)>();
    for item in items {
        let _ = ex_tx.send(item);
    }
    drop(ex_tx);

    let ex_completed = Arc::new(AtomicUsize::new(0));
    let manifest_lock = Arc::new(Mutex::new(()));

    std::thread::scope(|s| {
        for _ in 0..workers {
            let rx = ex_rx.clone();
            let logger = logger.clone();
            let ex_completed = Arc::clone(&ex_completed);
            let first_error = Arc::clone(&first_error);
            let progress = progress.clone();
            let manifest_lock = Arc::clone(&manifest_lock);

            s.spawn(move || {
                while let Ok((pkg, archive_path)) = rx.recv() {
                    if first_error.lock().is_ok_and(|g| g.is_some()) {
                        break;
                    }
                    let target_dir = if pkg.archive_install_path.trim().is_empty() {
                        base_dir.to_path_buf()
                    } else {
                        base_dir.join(&pkg.archive_install_path)
                    };
                    if let Err(e) = std::fs::create_dir_all(&target_dir) {
                        if let Ok(mut err_guard) = first_error.lock() {
                            if err_guard.is_none() {
                                *err_guard = Some(YagiError::Io {
                                    path: target_dir,
                                    source: e,
                                });
                            }
                        }
                        break;
                    }

                    let start = Instant::now();
                    match sevenz_rust2::decompress_file(&archive_path, &target_dir) {
                        Ok(()) => {
                            let elapsed = start.elapsed().as_secs_f64();
                            logger.info(format!(
                                "Finished installation of {} in {elapsed:.8}",
                                pkg.archive
                            ));
                            record_installed_package(base_dir, &pkg.archive_path, &manifest_lock);
                            if !keep {
                                let _ = std::fs::remove_file(&archive_path);
                            }
                            let done = ex_completed.fetch_add(1, Ordering::SeqCst) + 1;
                            if let Some(ref cb) = progress {
                                cb(InstallProgress::Extracting {
                                    completed: done,
                                    total,
                                    package: pkg.archive.clone(),
                                });
                            }
                        }
                        Err(e) => {
                            if let Ok(mut err_guard) = first_error.lock() {
                                if err_guard.is_none() {
                                    *err_guard = Some(YagiError::Extraction {
                                        archive: archive_path,
                                        dest: target_dir,
                                        message: e.to_string(),
                                    });
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_error.lock().ok().and_then(|mut g| g.take()) {
        return Err(err);
    }

    if let Some(ref cb) = progress {
        cb(InstallProgress::Finished {
            elapsed_secs: overall_start.elapsed().as_secs_f64(),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pkg(name: &str, archive_path: &str) -> QtPackage {
        QtPackage {
            name: name.to_string(),
            base_url: "https://download.qt.io".to_string(),
            archive_path: archive_path.to_string(),
            archive: format!("{name}.7z"),
            archive_install_path: String::new(),
            package_desc: String::new(),
            pkg_update_name: name.to_string(),
        }
    }

    #[test]
    fn skips_manifest_and_disk_installed_modules() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("6.8.0").join("msvc2022_64");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::create_dir_all(prefix.join("modules")).unwrap();
        fs::write(prefix.join("bin").join("qmake.exe"), b"").unwrap();
        fs::write(prefix.join("modules").join("Charts.json"), b"{}").unwrap();

        let mut manifest = HashSet::new();
        manifest.insert("online/qtsdkrepository/.../qtshadertools.7z".to_string());

        let qtbase = sample_pkg("qtbase", "online/.../qtbase.7z");
        let qtcharts = sample_pkg("qtcharts", "online/.../qtcharts.7z");
        let qtshadertools = sample_pkg("qtshadertools", "online/qtsdkrepository/.../qtshadertools.7z");
        let qtsvg = sample_pkg("qtsvg", "online/.../qtsvg.7z");

        assert!(is_package_installed(&qtbase, Some(&prefix), &manifest));
        assert!(is_package_installed(&qtcharts, Some(&prefix), &manifest));
        assert!(is_package_installed(&qtshadertools, Some(&prefix), &manifest));
        assert!(!is_package_installed(&qtsvg, Some(&prefix), &manifest));
    }
}
