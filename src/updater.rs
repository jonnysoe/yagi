use std::fs;
use std::path::Path;

use crate::archives::TargetConfig;
use crate::error::{Result, YagiError};
use crate::log::Logger;
use crate::metadata::get_arch_dir_name;
use crate::version::QtVersion;

pub fn update_qt_installation(
    target: &TargetConfig,
    base_path: &Path,
    logger: &Logger,
) -> Result<()> {
    let version_dir = target.version.dir_name();
    let arch_dir = get_arch_dir_name(&target.os_name, &target.arch);
    let prefix = base_path.join(&version_dir).join(&arch_dir);

    let is_non_desktop = matches!(
        target.arch.as_str(),
        "ios"
            | "android"
            | "wasm_32"
            | "wasm_singlethread"
            | "wasm_multithread"
            | "android_x86_64"
            | "android_arm64_v8a"
            | "android_x86"
            | "android_armv7"
            | "win64_msvc2019_arm64"
            | "win64_msvc2022_arm64_cross_compiled"
    );

    if !is_non_desktop {
        make_qtconf(&prefix)?;
        patch_qmake(&prefix, logger)?;
        if target.os_name.starts_with("windows") {
            patch_pkgconfig(&prefix, "c:/Users/qt/work/install", logger)?;
            patch_prl(&prefix, "c:/Users/qt/work/install/lib", logger)?;
            make_qtenv2(&prefix)?;
        }
        if target.version < QtVersion::new(6, 0, 0) {
            set_license(&prefix)?;
        }
        if target.version < QtVersion::new(5, 14, 0) {
            patch_qtcore(&prefix, logger)?;
        }
    } else if target.version < QtVersion::new(6, 0, 0) {
        patch_qmake(&prefix, logger)?;
        set_license(&prefix)?;
    }

    Ok(())
}

fn make_qtconf(prefix: &Path) -> Result<()> {
    let bin_dir = prefix.join("bin");
    if !bin_dir.exists() {
        return Ok(());
    }
    let qt_conf = bin_dir.join("qt.conf");
    fs::write(&qt_conf, "[Paths]\nPrefix=..\n").map_err(|e| YagiError::Io {
        path: qt_conf,
        source: e,
    })
}

fn make_qtenv2(prefix: &Path) -> Result<()> {
    let bin_dir = prefix.join("bin");
    if !bin_dir.exists() {
        return Ok(());
    }
    let qtenv2 = bin_dir.join("qtenv2.bat");
    let content = format!(
        "@echo off\r\n\
         echo Setting up environment for Qt usage...\r\n\
         set PATH={};%PATH%\r\n\
         cd /D {}\r\n\
         echo Remember to call vcvarsall.bat to complete environment setup!\r\n",
        bin_dir.display(),
        prefix.display()
    );
    fs::write(&qtenv2, content).map_err(|e| YagiError::Io {
        path: qtenv2,
        source: e,
    })
}

fn patch_qmake(prefix: &Path, logger: &Logger) -> Result<()> {
    let qmake = prefix.join("bin").join("qmake.exe");
    if !qmake.is_file() {
        return Ok(());
    }
    logger.info(format!("Patching {}", qmake.display()));
    let new_path = prefix.to_string_lossy().into_owned();
    let new_bytes = new_path.as_bytes();
    patch_binfile(&qmake, b"qt_prfxpath=", new_bytes)?;
    patch_binfile(&qmake, b"qt_epfxpath=", new_bytes)?;
    patch_binfile(&qmake, b"qt_hpfxpath=", new_bytes)?;
    Ok(())
}

fn patch_qtcore(prefix: &Path, logger: &Logger) -> Result<()> {
    let bin_dir = prefix.join("bin");
    let new_path = prefix.to_string_lossy().into_owned();
    let new_bytes = new_path.as_bytes();
    for dll in ["Qt5Cored.dll", "Qt5Core.dll"] {
        let path = bin_dir.join(dll);
        if path.is_file() {
            logger.info(format!("Patching {}", path.display()));
            patch_binfile(&path, b"qt_prfxpath=", new_bytes)?;
        }
    }
    Ok(())
}

fn patch_binfile(file: &Path, key: &[u8], newpath: &[u8]) -> Result<()> {
    if newpath.len() >= 256 {
        return Err(YagiError::Updater(
            "Qt Prefix path is too long (max 255 bytes).".to_string(),
        ));
    }
    let mut data = fs::read(file).map_err(|e| YagiError::Io {
        path: file.to_path_buf(),
        source: e,
    })?;
    let Some(idx) = data.windows(key.len()).position(|w| w == key) else {
        return Ok(());
    };
    let val_start = idx + key.len();
    let Some(old_len) = data[val_start..].iter().position(|&b| b == 0) else {
        return Ok(());
    };
    if newpath.len() > old_len {
        return Err(YagiError::Updater(format!(
            "Prefix path '{}' exceeds binary slot ({old_len} bytes)",
            String::from_utf8_lossy(newpath)
        )));
    }
    data[val_start..val_start + newpath.len()].copy_from_slice(newpath);
    data[val_start + newpath.len()..val_start + old_len].fill(0);
    fs::write(file, data).map_err(|e| YagiError::Io {
        path: file.to_path_buf(),
        source: e,
    })
}

fn patch_pkgconfig(prefix: &Path, old_value: &str, logger: &Logger) -> Result<()> {
    let pc_dir = prefix.join("lib").join("pkgconfig");
    if !pc_dir.is_dir() {
        return Ok(());
    }
    let old_prefix = format!("prefix={old_value}");
    let new_prefix = format!("prefix={}", prefix.display());
    for entry in fs::read_dir(&pc_dir).map_err(|e| YagiError::Io {
        path: pc_dir.clone(),
        source: e,
    })? {
        let path = entry
            .map_err(|e| YagiError::Io {
                path: pc_dir.clone(),
                source: e,
            })?
            .path();
        if path.extension().and_then(|e| e.to_str()) == Some("pc") {
            logger.info(format!("Patching {}", path.display()));
            if let Ok(text) = fs::read_to_string(&path) {
                let updated = text.replace(&old_prefix, &new_prefix);
                fs::write(&path, updated).map_err(|e| YagiError::Io {
                    path: path.clone(),
                    source: e,
                })?;
            }
        }
    }
    Ok(())
}

fn patch_prl(prefix: &Path, old_value: &str, logger: &Logger) -> Result<()> {
    let lib_dir = prefix.join("lib");
    if !lib_dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&lib_dir).map_err(|e| YagiError::Io {
        path: lib_dir.clone(),
        source: e,
    })? {
        let path = entry
            .map_err(|e| YagiError::Io {
                path: lib_dir.clone(),
                source: e,
            })?
            .path();
        if path.extension().and_then(|e| e.to_str()) == Some("prl") {
            logger.info(format!("Patching {}", path.display()));
            if let Ok(text) = fs::read_to_string(&path) {
                let updated = text.replace(old_value, "$$[QT_INSTALL_LIBS]");
                fs::write(&path, updated).map_err(|e| YagiError::Io {
                    path: path.clone(),
                    source: e,
                })?;
            }
        }
    }
    Ok(())
}

fn set_license(prefix: &Path) -> Result<()> {
    let qconfig = prefix.join("mkspecs").join("qconfig.pri");
    if !qconfig.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&qconfig).map_err(|e| YagiError::Io {
        path: qconfig.clone(),
        source: e,
    })?;
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if line.starts_with("QT_EDITION =") {
            out.push_str("QT_EDITION = OpenSource\n");
        } else if line.starts_with("QT_LICHECK =") {
            out.push_str("QT_LICHECK =\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    fs::write(&qconfig, out).map_err(|e| YagiError::Io {
        path: qconfig,
        source: e,
    })
}
