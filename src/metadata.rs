use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use roxmltree::Document;

use crate::error::{Result, YagiError};
use crate::http::{HttpClient, join_url};
use crate::log::Logger;
use crate::version::{QtVersion, VersionSpec, get_semantic_version};

#[derive(Debug, Clone)]
pub struct ArchiveId {
    pub category: String,
    pub host: String,
    pub target: String,
}

impl ArchiveId {
    pub fn new(category: &str, host: &str, target: &str) -> Result<Self> {
        let valid_targets: &[&str] = match host {
            "windows" => &["android", "desktop", "winrt"],
            "windows_arm64" => &["desktop"],
            "all_os" => &["wasm", "qt", "android"],
            "linux" => &["android", "desktop"],
            "linux_arm64" => &["desktop"],
            "mac" => &["android", "desktop", "ios"],
            _ => return Err(YagiError::CliInput(format!("Invalid host '{host}'"))),
        };
        if !valid_targets.contains(&target) {
            return Err(YagiError::CliInput(format!(
                "'{target}' is not a valid target for host '{host}'"
            )));
        }
        Ok(Self {
            category: category.to_string(),
            host: host.to_string(),
            target: target.to_string(),
        })
    }

    pub fn targets_for_host(host: &str) -> Result<&'static [&'static str]> {
        match host {
            "windows" => Ok(&["android", "desktop", "winrt"]),
            "windows_arm64" => Ok(&["desktop"]),
            "all_os" => Ok(&["wasm", "qt", "android"]),
            "linux" => Ok(&["android", "desktop"]),
            "linux_arm64" => Ok(&["desktop"]),
            "mac" => Ok(&["android", "desktop", "ios"]),
            _ => Err(YagiError::CliInput(format!("Invalid host '{host}'"))),
        }
    }

    pub fn to_os_arch(&self) -> String {
        match self.host.as_str() {
            "all_os" => "all_os".to_string(),
            "windows" => "windows_x86".to_string(),
            "windows_arm64" | "linux_arm64" => self.host.clone(),
            other => format!("{other}_x64"),
        }
    }

    pub fn to_url(&self) -> String {
        format!("online/qtsdkrepository/{}/{}/", self.to_os_arch(), self.target)
    }

    pub fn to_folder(&self, version: &QtVersion, compact: &str, extension: Option<&str>) -> String {
        let base = format!("{}{}_{}", self.category, version.major, compact);
        let with_ext = match extension {
            Some(ext) if !ext.is_empty() => format!("{base}_{ext}"),
            _ => base.clone(),
        };
        if *version < QtVersion::new(6, 8, 0) || (self.host == "all_os" && self.target == "qt") {
            with_ext
        } else {
            format!("{base}/{with_ext}")
        }
    }

    pub fn all_extensions(&self, version: &QtVersion) -> Vec<&'static str> {
        if self.host == "windows" && *version >= QtVersion::new(6, 11, 0) {
            return vec![
                "llvm_mingw",
                "mingw",
                "msvc2022_64",
                "msvc2022_arm64_cross_compiled",
            ];
        }
        if self.target == "desktop"
            && ((*version >= QtVersion::new(6, 2, 0) && *version < QtVersion::new(6, 5, 0))
                || (*version >= QtVersion::new(5, 13, 1) && *version < QtVersion::new(6, 0, 0)))
        {
            return vec!["", "wasm"];
        }
        if self.target == "desktop"
            && *version >= QtVersion::new(6, 5, 0)
            && *version < QtVersion::new(6, 7, 0)
        {
            return vec!["", "wasm_singlethread", "wasm_multithread"];
        }
        if self.target == "wasm" && *version >= QtVersion::new(6, 5, 0) {
            return vec!["wasm_singlethread", "wasm_multithread"];
        }
        if self.target == "android" && *version >= QtVersion::new(6, 0, 0) {
            return vec!["x86_64", "x86", "armv7", "arm64_v8a"];
        }
        vec![""]
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PackageUpdate {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub release_date: String,
    pub full_version: String,
    pub dependencies: Vec<String>,
    pub downloadable_archives: Vec<String>,
    pub archive_install_paths: Vec<String>,
    pub compressed_size: String,
    pub uncompressed_size: String,
}

impl PackageUpdate {
    pub fn effective_name(&self) -> String {
        // Handle `.debug_info` or similar if needed, otherwise return name.
        self.name.clone()
    }

    pub fn arch(&self) -> &str {
        self.name.rsplit('.').next().unwrap_or("")
    }

    pub fn version(&self) -> Option<QtVersion> {
        QtVersion::parse_permissive(&self.full_version).ok()
    }

    pub fn is_base_package(&self) -> bool {
        let Some(v) = self.version() else {
            return false;
        };
        let vs = v.compact_str();
        let arch = self.arch();
        self.name == format!("qt.qt{}.{vs}.{arch}", v.major)
            || self.name == format!("qt.{vs}.{arch}")
    }
}

pub fn parse_updates_xml(xml_text: &str) -> Result<Vec<PackageUpdate>> {
    let doc = Document::parse(xml_text)?;
    let mut updates = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("PackageUpdate")) {
        let text_of = |tag: &str| -> String {
            node.children()
                .find(|c| c.has_tag_name(tag))
                .and_then(|c| c.text())
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let split_csv = |s: &str| -> Vec<String> {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        };

        let name = text_of("Name");
        let display_name = text_of("DisplayName");
        let description = text_of("Description");
        let release_date = text_of("ReleaseDate");
        let full_version = text_of("Version");
        let dependencies = split_csv(&text_of("Dependencies"));
        let mut downloadable_archives = split_csv(&text_of("DownloadableArchives"));
        let mut archive_install_paths = Vec::new();
        let compressed_size = text_of("CompressedSize");
        let uncompressed_size = text_of("UncompressedSize");

        // Check Operations/Operation[@name='Extract']/Argument
        if let Some(ops) = node.children().find(|c| c.has_tag_name("Operations")) {
            let mut extract_args = Vec::new();
            for op in ops.children().filter(|c| {
                c.has_tag_name("Operation") && c.attribute("name") == Some("Extract")
            }) {
                for arg in op.children().filter(|c| c.has_tag_name("Argument")) {
                    if let Some(t) = arg.text() {
                        extract_args.push(t.trim().to_string());
                    }
                }
            }
            if !extract_args.is_empty() {
                archive_install_paths.clear();
                downloadable_archives.clear();
                for pair in extract_args.chunks(2) {
                    if pair.len() == 2 {
                        archive_install_paths
                            .push(pair[0].strip_prefix("@TargetDir@/").unwrap_or(&pair[0]).to_string());
                        downloadable_archives.push(pair[1].clone());
                    }
                }
            }
        }

        updates.push(PackageUpdate {
            name,
            display_name,
            description,
            release_date,
            full_version,
            dependencies,
            downloadable_archives,
            archive_install_paths,
            compressed_size,
            uncompressed_size,
        });
    }
    Ok(updates)
}

pub fn parse_href_links(html: &str) -> Vec<String> {
    let re = Regex::new(r#"href="([^"]+)""#).expect("valid href regex");
    re.captures_iter(html)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .collect()
}

pub fn extension_for_arch(arch: &str, version: &QtVersion) -> &'static str {
    if arch == "wasm_32" {
        "wasm"
    } else if arch == "wasm_singlethread" {
        "wasm_singlethread"
    } else if arch == "wasm_multithread" {
        "wasm_multithread"
    } else if arch.starts_with("android_") && *version >= QtVersion::new(6, 0, 0) {
        match &arch["android_".len()..] {
            "x86_64" => "x86_64",
            "x86" => "x86",
            "armv7" => "armv7",
            "arm64_v8a" => "arm64_v8a",
            _ => "",
        }
    } else if arch.starts_with("win64_") && *version >= QtVersion::new(6, 11, 0) {
        match &arch["win64_".len()..] {
            "llvm_mingw" => "llvm_mingw",
            "mingw" => "mingw",
            "msvc2022_64" => "msvc2022_64",
            "msvc2022_arm64_cross_compiled" => "msvc2022_arm64_cross_compiled",
            _ => "",
        }
    } else {
        ""
    }
}

pub fn get_arch_dir_name(_host: &str, arch: &str) -> String {
    if let Some(rest) = arch.strip_prefix("win64_mingw") {
        format!("mingw{rest}_64")
    } else if let Some(rest) = arch.strip_prefix("win64_llvm_") {
        format!("llvm-{rest}_64")
    } else if let Some(rest) = arch.strip_prefix("win32_mingw") {
        format!("mingw{rest}_32")
    } else if arch.starts_with("win") && arch.len() > 6 {
        if let Some(stripped) = arch.strip_suffix("_cross_compiled") {
            stripped[6..].to_string()
        } else {
            arch[6..].to_string()
        }
    } else {
        arch.to_string()
    }
}

pub fn select_default_mingw(arches: &[String]) -> Option<String> {
    let re = Regex::new(r"^win(?P<bits>\d+)_mingw(?P<ver>\d+)?$").expect("valid mingw regex");
    let mut best: Option<(String, u64, Option<u64>)> = None;
    for a in arches {
        if let Some(caps) = re.captures(a) {
            let bits: u64 = caps["bits"].parse().unwrap_or(0);
            let ver: Option<u64> = caps.name("ver").and_then(|m| m.as_str().parse().ok());
            let replace = match &best {
                None => true,
                Some((_, b_bits, b_ver)) => {
                    if bits != *b_bits {
                        bits > *b_bits
                    } else {
                        match (ver, b_ver) {
                            (None, Some(_)) => true,
                            (Some(_), None) => false,
                            (Some(v), Some(bv)) => v > *bv,
                            (None, None) => false,
                        }
                    }
                }
            };
            if replace {
                best = Some((a.clone(), bits, ver));
            }
        }
    }
    best.map(|(a, _, _)| a)
}

pub fn select_default_msvc(arches: &[String]) -> Option<String> {
    let priority = [
        "win64_msvc2022_64",
        "win64_msvc2019_64",
        "win64_msvc2017_64",
        "win64_msvc2015_64",
        "windows_msvc2022_arm64",
        "win64_msvc2019_arm64",
    ];
    for p in priority {
        if arches.iter().any(|a| a == p) {
            return Some(p.to_string());
        }
    }
    arches.iter().find(|a| a.contains("msvc")).cloned()
}

pub struct MetadataClient<'a> {
    pub http: &'a HttpClient,
    pub base_url: &'a str,
    pub logger: &'a Logger,
}

impl<'a> MetadataClient<'a> {
    pub fn fetch_versions(
        &self,
        archive_id: &ArchiveId,
        spec: Option<&VersionSpec>,
    ) -> Result<Vec<Vec<QtVersion>>> {
        let dir_url = join_url(self.base_url, &archive_id.to_url());
        let html = self.http.get_text(&dir_url)?;
        let re = Regex::new(r"^qt(?P<major>\d+)_(?P<ver>\d+(?:_\d+)*)(?P<preview>_preview)?/?$")
            .expect("valid qt folder regex");

        let mut set = BTreeSet::new();
        for link in parse_href_links(&html) {
            let trimmed = link.trim_end_matches('/');
            if let Some(caps) = re.captures(trimmed) {
                let is_preview = caps.name("preview").is_some();
                if let Some(ver) = get_semantic_version(&caps["ver"], is_preview) {
                    if spec.is_none_or(|s| s.matches(&ver)) {
                        set.insert(ver);
                    }
                }
            }
        }

        let mut grouped: BTreeMap<(u64, u64), Vec<QtVersion>> = BTreeMap::new();
        for v in set {
            grouped.entry((v.major, v.minor)).or_default().push(v);
        }
        Ok(grouped.into_values().collect())
    }

    pub fn fetch_latest_version(
        &self,
        archive_id: &ArchiveId,
        spec: Option<&VersionSpec>,
    ) -> Result<QtVersion> {
        let versions = self.fetch_versions(archive_id, spec)?;
        versions
            .into_iter()
            .flatten()
            .max()
            .ok_or_else(|| YagiError::ArchiveList("No matching Qt versions found".to_string()))
    }

    pub fn resolve_version(&self, archive_id: &ArchiveId, version_or_spec: &str) -> Result<QtVersion> {
        if version_or_spec.eq_ignore_ascii_case("latest") {
            return self.fetch_latest_version(archive_id, None);
        }
        if let Ok(v) = version_or_spec.parse::<QtVersion>() {
            return Ok(v);
        }
        let spec = VersionSpec::parse(version_or_spec)?;
        let v = self.fetch_latest_version(archive_id, Some(&spec))?;
        self.logger
            .info(format!("Resolved spec '{version_or_spec}' to {v}"));
        Ok(v)
    }

    pub fn fetch_arches(&self, archive_id: &ArchiveId, version: &QtVersion) -> Result<Vec<String>> {
        let mut arches = BTreeSet::new();
        let compact = version.compact_str();
        for ext in archive_id.all_extensions(version) {
            let ext_opt = if ext.is_empty() { None } else { Some(ext) };
            let folder = archive_id.to_folder(version, &compact, ext_opt);
            let xml_url = join_url(
                self.base_url,
                &format!("{}{folder}/Updates.xml", archive_id.to_url()),
            );
            let Ok(xml_text) = self.http.get_text(&xml_url) else {
                continue;
            };
            let updates = parse_updates_xml(&xml_text)?;
            for pkg in updates {
                if pkg.is_base_package() {
                    arches.insert(pkg.arch().to_string());
                }
            }
        }
        Ok(arches.into_iter().collect())
    }

    pub fn resolve_windows_arch(
        &self,
        archive_id: &ArchiveId,
        version: &QtVersion,
        explicit_arch: Option<&str>,
        use_gcc: bool,
    ) -> Result<String> {
        if let Some(a) = explicit_arch {
            if !a.is_empty() {
                return Ok(a.to_string());
            }
        }
        let arches = self.fetch_arches(archive_id, version)?;
        if use_gcc {
            select_default_mingw(&arches).ok_or_else(|| {
                YagiError::CliInput(format!(
                    "No MinGW/GCC architecture found for Qt {version} (available: {})",
                    arches.join(", ")
                ))
            })
        } else {
            select_default_msvc(&arches).ok_or_else(|| {
                YagiError::CliInput(format!(
                    "No MSVC architecture found for Qt {version} (available: {})",
                    arches.join(", ")
                ))
            })
        }
    }

    pub fn fetch_updates_for_arch(
        &self,
        archive_id: &ArchiveId,
        version: &QtVersion,
        arch: &str,
    ) -> Result<Vec<(String, PackageUpdate)>> {
        let compact = version.compact_str();
        let ext = extension_for_arch(arch, version);
        let ext_opt = if ext.is_empty() { None } else { Some(ext) };
        let folder = archive_id.to_folder(version, &compact, ext_opt);
        let target_folder = format!("{}{folder}", archive_id.to_url());
        let xml_url = join_url(self.base_url, &format!("{target_folder}/Updates.xml"));
        let xml_text = self.http.get_text(&xml_url)?;
        let updates = parse_updates_xml(&xml_text)?;
        Ok(updates
            .into_iter()
            .map(|u| (target_folder.clone(), u))
            .collect())
    }

    pub fn fetch_modules(
        &self,
        archive_id: &ArchiveId,
        version: &QtVersion,
        arch: &str,
    ) -> Result<Vec<PackageUpdate>> {
        let updates = self.fetch_updates_for_arch(archive_id, version, arch)?;
        let mut modules = Vec::new();
        for (_, pkg) in updates {
            if pkg.is_base_package() || !pkg.name.ends_with(&format!(".{arch}")) {
                continue;
            }
            if pkg.downloadable_archives.is_empty() {
                continue;
            }
            let short = Self::extract_module_short_name(&pkg.name, arch);
            if short.contains('.') {
                continue;
            }
            modules.push(pkg);
        }
        Ok(modules)
    }

    pub fn extract_module_short_name(pkg_name: &str, arch: &str) -> String {
        let without_arch = pkg_name
            .strip_suffix(&format!(".{arch}"))
            .unwrap_or(pkg_name);
        let re = Regex::new(r"^(?:preview\.)?qt\.(?:qt\d+\.)?\d+\.(?:addons\.)?(.+)$")
            .expect("valid module regex");
        if let Some(caps) = re.captures(without_arch) {
            return caps[1].to_string();
        }
        without_arch
            .rsplit('.')
            .next()
            .unwrap_or(without_arch)
            .to_string()
    }

    pub fn fetch_tools(&self, archive_id: &ArchiveId) -> Result<Vec<String>> {
        let url = join_url(self.base_url, &archive_id.to_url());
        let html = self.http.get_text(&url)?;
        let mut tools = BTreeSet::new();
        for link in parse_href_links(&html) {
            let trimmed = link.trim_end_matches('/');
            if trimmed.starts_with("tools_") || trimmed == "sdktool" {
                tools.insert(trimmed.to_string());
            }
        }
        Ok(tools.into_iter().collect())
    }

    pub fn fetch_tool_variants(
        &self,
        archive_id: &ArchiveId,
        tool_name: &str,
    ) -> Result<Vec<(String, PackageUpdate)>> {
        let normalized = if tool_name.starts_with("tools_") || tool_name == "sdktool" {
            tool_name.to_string()
        } else {
            format!("tools_{tool_name}")
        };
        let target_folder = format!("{}{normalized}", archive_id.to_url());
        let xml_url = join_url(self.base_url, &format!("{target_folder}/Updates.xml"));
        let xml_text = self.http.get_text(&xml_url)?;
        let updates = parse_updates_xml(&xml_text)?;
        Ok(updates
            .into_iter()
            .map(|u| (target_folder.clone(), u))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_msvc_and_mingw_defaults() {
        let arches = vec![
            "win64_mingw".to_string(),
            "win64_msvc2019_64".to_string(),
            "win64_msvc2022_64".to_string(),
        ];
        assert_eq!(select_default_msvc(&arches).as_deref(), Some("win64_msvc2022_64"));
        assert_eq!(select_default_mingw(&arches).as_deref(), Some("win64_mingw"));

        let legacy_mingw = vec!["win32_mingw73".to_string(), "win64_mingw81".to_string()];
        assert_eq!(select_default_mingw(&legacy_mingw).as_deref(), Some("win64_mingw81"));
    }

    #[test]
    fn parses_updates_xml_package() {
        let xml = r#"<Updates>
            <PackageUpdate>
                <Name>qt.qt6.680.win64_msvc2022_64</Name>
                <DisplayName>MSVC 2022 64-bit</DisplayName>
                <Description>Qt 6.8.0 MSVC 2022</Description>
                <ReleaseDate>2024-10-08</ReleaseDate>
                <Version>6.8.0-0-202410081200</Version>
                <DownloadableArchives>qtbase-Windows-Windows_11-MSVC2022-X86_64.7z</DownloadableArchives>
            </PackageUpdate>
        </Updates>"#;
        let updates = parse_updates_xml(xml).unwrap();
        assert_eq!(updates.len(), 1);
        assert!(updates[0].is_base_package());
        assert_eq!(updates[0].arch(), "win64_msvc2022_64");
    }

    #[test]
    fn extracts_module_short_names_including_debug_information() {
        assert_eq!(
            MetadataClient::extract_module_short_name(
                "qt.qt6.6130.addons.qt5compat.win64_msvc2022_64",
                "win64_msvc2022_64"
            ),
            "qt5compat"
        );
        assert_eq!(
            MetadataClient::extract_module_short_name(
                "qt.qt6.6130.addons.qt5compat.debug_information.win64_msvc2022_64",
                "win64_msvc2022_64"
            ),
            "qt5compat.debug_information"
        );
        assert_eq!(
            MetadataClient::extract_module_short_name(
                "qt.qt6.6130.debug_info.win64_msvc2022_64",
                "win64_msvc2022_64"
            ),
            "debug_info"
        );
    }
}
