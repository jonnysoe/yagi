use std::collections::{BTreeSet, HashMap, HashSet};

use crate::error::{Result, YagiError};
use crate::http::{HttpClient, join_url};
use crate::log::Logger;
use crate::metadata::{ArchiveId, MetadataClient, extension_for_arch, parse_updates_xml};
use crate::version::QtVersion;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct QtPackage {
    pub name: String,
    pub base_url: String,
    pub archive_path: String,
    pub archive: String,
    pub archive_install_path: String,
    pub package_desc: String,
    pub pkg_update_name: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct TargetConfig {
    pub version: QtVersion,
    pub target: String,
    pub arch: String,
    pub os_name: String,
}

pub fn resolve_qt_packages(
    http: &HttpClient,
    logger: &Logger,
    base_url: &str,
    archive_id: &ArchiveId,
    version: &QtVersion,
    arch: &str,
    modules: &[String],
    subarchives: Option<&[String]>,
    include_base: bool,
) -> Result<Vec<QtPackage>> {
    let meta = MetadataClient {
        http,
        base_url,
        logger,
    };

    let mut all_updates = meta.fetch_updates_for_arch(archive_id, version, arch)?;

    // Qt 6.8+ extension repositories (e.g. qtwebengine, qtpdf)
    if *version >= QtVersion::new(6, 8, 0) {
        let ext_arch = if archive_id.host == "windows" {
            arch.strip_prefix("win64_")
                .unwrap_or(arch)
                .strip_suffix("_cross_compiled")
                .unwrap_or(arch.strip_prefix("win64_").unwrap_or(arch))
        } else {
            arch
        };
        let os_seg = archive_id.to_os_arch();
        let compact = version.compact_str();
        for ext in ["qtwebengine", "qtpdf"] {
            let ext_folder = format!("online/qtsdkrepository/{os_seg}/extensions/{ext}/{compact}/{ext_arch}");
            let xml_url = join_url(base_url, &format!("{ext_folder}/Updates.xml"));
            if let Ok(xml_text) = http.get_text(&xml_url) {
                if let Ok(ext_updates) = parse_updates_xml(&xml_text) {
                    logger.info(format!("Found extension {ext}"));
                    for u in ext_updates {
                        all_updates.push((ext_folder.clone(), u));
                    }
                }
            }
        }
    }

    let all_extra = modules.iter().any(|m| m == "all");
    let requested_modules: HashSet<String> = modules
        .iter()
        .filter(|m| *m != "all")
        .cloned()
        .collect();

    let mut module_to_candidates: HashMap<String, Vec<String>> = HashMap::new();
    let vs = version.compact_str();
    let base_pkg_names = vec![
        format!("qt.qt{}.{vs}.{arch}", version.major),
        format!("qt.{vs}.{arch}"),
    ];
    if include_base && !all_extra {
        module_to_candidates.insert("qt_base".to_string(), base_pkg_names.clone());
    }

    if !all_extra {
        let prefix = format!("qt.qt{}.{vs}.", version.major);
        let basic_prefix = format!("qt.{vs}.");
        for m in &requested_modules {
            let candidates = vec![
                format!("{prefix}{m}.{arch}"),
                format!("{basic_prefix}{m}.{arch}"),
                format!("{prefix}addons.{m}.{arch}"),
                format!("{basic_prefix}addons.{m}.{arch}"),
                format!("extensions.{m}.{vs}.{arch}"),
            ];
            module_to_candidates.insert(m.clone(), candidates);
        }
    }

    let mut candidate_to_module: HashMap<String, String> = HashMap::new();
    for (mod_name, cands) in &module_to_candidates {
        for c in cands {
            candidate_to_module.insert(c.clone(), mod_name.clone());
        }
    }

    let mut matched_modules: HashSet<String> = HashSet::new();
    let mut packages = Vec::new();
    let subarchive_set: Option<HashSet<&str>> = subarchives
        .map(|s| s.iter().map(|x| x.as_str()).collect());

    for (folder, pkg) in all_updates {
        if !include_base && pkg.is_base_package() {
            continue;
        }
        if !all_extra {
            if let Some(mod_name) = candidate_to_module.get(&pkg.effective_name()) {
                matched_modules.insert(mod_name.clone());
            } else {
                continue;
            }
        } else if !pkg.effective_name().contains(arch) {
            continue;
        }

        let should_filter = subarchive_set.is_some()
            && (pkg.is_base_package() || pkg.name.contains("debug_info"));

        for (idx, archive) in pkg.downloadable_archives.iter().enumerate() {
            let archive_name = archive.split('-').next().unwrap_or(archive).to_string();
            if should_filter {
                if let Some(ref set) = subarchive_set {
                    if !set.contains(archive_name.as_str()) {
                        continue;
                    }
                }
            }
            let install_path = pkg
                .archive_install_paths
                .get(idx)
                .cloned()
                .unwrap_or_default();
            let archive_path = format!(
                "{}/{}/{}{}",
                folder.trim_end_matches('/'),
                pkg.name,
                pkg.full_version,
                archive
            );
            packages.push(QtPackage {
                name: archive_name,
                base_url: base_url.to_string(),
                archive_path,
                archive: archive.clone(),
                archive_install_path: install_path,
                package_desc: pkg.description.clone(),
                pkg_update_name: pkg.name.clone(),
            });
        }
    }

    if !all_extra {
        let missing: BTreeSet<String> = module_to_candidates
            .keys()
            .filter(|m| !matched_modules.contains(*m))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let list: Vec<String> = missing.into_iter().collect();
            return Err(YagiError::NoPackageFound(format!(
                "The packages {:?} were not found while parsing XML of package information!",
                list
            )));
        }
    }

    let _ = extension_for_arch(arch, version);
    Ok(packages)
}

pub fn resolve_tool_packages(
    http: &HttpClient,
    logger: &Logger,
    base_url: &str,
    archive_id: &ArchiveId,
    tool_name: &str,
    tool_variant: Option<&str>,
) -> Result<Vec<QtPackage>> {
    let meta = MetadataClient {
        http,
        base_url,
        logger,
    };
    let variants = meta.fetch_tool_variants(archive_id, tool_name)?;
    let mut packages = Vec::new();
    for (folder, pkg) in variants {
        if let Some(variant) = tool_variant {
            if pkg.name != variant {
                continue;
            }
        }
        for (idx, archive) in pkg.downloadable_archives.iter().enumerate() {
            let archive_name = archive.split('-').next().unwrap_or(archive).to_string();
            let install_path = pkg
                .archive_install_paths
                .get(idx)
                .cloned()
                .unwrap_or_default();
            let archive_path = format!(
                "{}/{}/{}{}",
                folder.trim_end_matches('/'),
                pkg.name,
                pkg.full_version,
                archive
            );
            packages.push(QtPackage {
                name: archive_name,
                base_url: base_url.to_string(),
                archive_path,
                archive: archive.clone(),
                archive_install_path: install_path,
                package_desc: pkg.description.clone(),
                pkg_update_name: pkg.name.clone(),
            });
        }
    }
    if packages.is_empty() {
        return Err(YagiError::NoPackageFound(format!(
            "No packages found for tool '{tool_name}'"
        )));
    }
    Ok(packages)
}
