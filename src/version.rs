use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use crate::error::{Result, YagiError};

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct QtVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_preview: bool,
    pub build: Option<String>,
}

impl QtVersion {
    pub fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            is_preview: false,
            build: None,
        }
    }

    pub fn preview(major: u64, minor: u64) -> Self {
        Self {
            major,
            minor,
            patch: 0,
            is_preview: true,
            build: None,
        }
    }

    /// Parses permissive version strings from `Updates.xml` (e.g. `6.8.0-0-202410081234`, `1.33-202102101246`).
    pub fn parse_permissive(s: &str) -> Result<Self> {
        let s = s.trim();
        let (ver_part, build_part) = match s.split_once('-') {
            Some((v, b)) => (v, Some(b.to_string())),
            None => (s, None),
        };
        let mut parts = ver_part.split('.');
        let major = parts
            .next()
            .and_then(|p| p.parse::<u64>().ok())
            .ok_or_else(|| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
        let minor = match parts.next() {
            Some(p) => p
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(p) => p
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?,
            None => 0,
        };
        if parts.next().is_some() {
            return Err(YagiError::CliInput(format!("Invalid version string: '{s}'")));
        }
        Ok(Self {
            major,
            minor,
            patch,
            is_preview: false,
            build: build_part,
        })
    }

    pub fn dir_name(&self) -> String {
        if self.major == 5 && self.minor == 9 && self.patch == 0 {
            "5.9".to_string()
        } else {
            format!("{}.{}.{}", self.major, self.minor, self.patch)
        }
    }

    pub fn compact_str(&self) -> String {
        if self.major == 5 && self.minor == 9 && self.patch == 0 {
            format!("{}{}", self.major, self.minor)
        } else {
            format!("{}{}{}", self.major, self.minor, self.patch)
        }
    }
}

impl FromStr for QtVersion {
    type Err = YagiError;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        if let Some(prefix) = s.strip_suffix("-preview") {
            let (maj, min) = prefix
                .split_once('.')
                .ok_or_else(|| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            let major = maj
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            let minor = min
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            return Ok(Self::preview(major, minor));
        }

        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() == 3 {
            let major = parts[0]
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            let minor = parts[1]
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            let patch = parts[2]
                .parse::<u64>()
                .map_err(|_| YagiError::CliInput(format!("Invalid version string: '{s}'")))?;
            return Ok(Self::new(major, minor, patch));
        }
        Err(YagiError::CliInput(format!("Invalid version string: '{s}'")))
    }
}

impl fmt::Display for QtVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_preview {
            write!(f, "{}.{}-preview", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

impl Ord for QtVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch, !self.is_preview)
            .cmp(&(other.major, other.minor, other.patch, !other.is_preview))
    }
}

impl PartialOrd for QtVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Converts a Qt repository folder version token (`596`, `5152`, `680`, `6_7_3`) into `QtVersion`.
pub fn get_semantic_version(qt_ver: &str, is_preview: bool) -> Option<QtVersion> {
    if qt_ver.is_empty() {
        return None;
    }
    if qt_ver.contains('_') {
        let parts: Vec<&str> = qt_ver.split('_').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let major = parts[0].parse::<u64>().ok()?;
        let minor = parts[1].parse::<u64>().ok()?;
        let patch = if parts.len() == 3 {
            parts[2].parse::<u64>().ok()?
        } else {
            0
        };
        if is_preview {
            let combined = if patch > 0 {
                format!("{minor}{patch}").parse::<u64>().ok()?
            } else {
                minor
            };
            return Some(QtVersion::preview(major, combined));
        }
        return Some(QtVersion::new(major, minor, patch));
    }

    if !qt_ver.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    if is_preview {
        let major = qt_ver[..1].parse::<u64>().ok()?;
        let minor = qt_ver[1..].parse::<u64>().ok()?;
        return Some(QtVersion::preview(major, minor));
    }

    match qt_ver.len() {
        2 => Some(QtVersion::new(
            qt_ver[..1].parse().ok()?,
            qt_ver[1..2].parse().ok()?,
            0,
        )),
        3 => Some(QtVersion::new(
            qt_ver[..1].parse().ok()?,
            qt_ver[1..2].parse().ok()?,
            qt_ver[2..3].parse().ok()?,
        )),
        n if n >= 4 => Some(QtVersion::new(
            qt_ver[..1].parse().ok()?,
            qt_ver[1..3].parse().ok()?,
            qt_ver[3..].parse().ok()?,
        )),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum SpecOp {
    Any,
    Eq(Pattern),
    Ge(QtVersion),
    Gt(QtVersion),
    Le(QtVersion),
    Lt(QtVersion),
}

#[derive(Debug, Clone)]
struct Pattern {
    major: Option<u64>,
    minor: Option<u64>,
    patch: Option<u64>,
}

impl Pattern {
    fn matches(&self, v: &QtVersion) -> bool {
        self.major.is_none_or(|m| m == v.major)
            && self.minor.is_none_or(|m| m == v.minor)
            && self.patch.is_none_or(|p| p == v.patch)
    }
}

#[derive(Debug, Clone)]
pub struct VersionSpec {
    raw: String,
    clauses: Vec<SpecOp>,
}

impl VersionSpec {
    pub fn parse(spec: &str) -> Result<Self> {
        let raw = spec.trim().to_string();
        if raw.is_empty() {
            return Err(YagiError::CliInput("Empty version specification".to_string()));
        }
        let mut clauses = Vec::new();
        for part in raw.split(',') {
            let p = part.trim();
            if p == "*" {
                clauses.push(SpecOp::Any);
            } else if let Some(rest) = p.strip_prefix(">=") {
                clauses.push(SpecOp::Ge(parse_partial_bound(rest.trim())?));
            } else if let Some(rest) = p.strip_prefix("<=") {
                clauses.push(SpecOp::Le(parse_partial_bound(rest.trim())?));
            } else if let Some(rest) = p.strip_prefix('>') {
                clauses.push(SpecOp::Gt(parse_partial_bound(rest.trim())?));
            } else if let Some(rest) = p.strip_prefix('<') {
                clauses.push(SpecOp::Lt(parse_partial_bound(rest.trim())?));
            } else {
                let pat_str = p.strip_prefix("==").unwrap_or(p).trim();
                clauses.push(SpecOp::Eq(parse_pattern(pat_str)?));
            }
        }
        Ok(Self { raw, clauses })
    }

    pub fn matches(&self, v: &QtVersion) -> bool {
        self.clauses.iter().all(|c| match c {
            SpecOp::Any => true,
            SpecOp::Eq(pat) => pat.matches(v),
            SpecOp::Ge(b) => v >= b,
            SpecOp::Gt(b) => v > b,
            SpecOp::Le(b) => v <= b,
            SpecOp::Lt(b) => v < b,
        })
    }
}

impl fmt::Display for VersionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

fn parse_partial_bound(s: &str) -> Result<QtVersion> {
    if let Ok(v) = QtVersion::from_str(s) {
        return Ok(v);
    }
    QtVersion::parse_permissive(s)
}

fn parse_pattern(s: &str) -> Result<Pattern> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Err(YagiError::CliInput(format!("Invalid version spec: '{s}'")));
    }
    let parse_part = |idx: usize| -> Result<Option<u64>> {
        match parts.get(idx).copied() {
            None | Some("*") => Ok(None),
            Some(val) => val
                .parse::<u64>()
                .map(Some)
                .map_err(|_| YagiError::CliInput(format!("Invalid version spec: '{s}'"))),
        }
    };
    Ok(Pattern {
        major: parse_part(0)?,
        minor: parse_part(1)?,
        patch: parse_part(2)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_semantic_folders() {
        assert_eq!(get_semantic_version("680", false), Some(QtVersion::new(6, 8, 0)));
        assert_eq!(get_semantic_version("5152", false), Some(QtVersion::new(5, 15, 2)));
        assert_eq!(get_semantic_version("59", false), Some(QtVersion::new(5, 9, 0)));
        assert_eq!(get_semantic_version("6_7_3", false), Some(QtVersion::new(6, 7, 3)));
    }

    #[test]
    fn spec_matching() {
        let spec = VersionSpec::parse("6.8").unwrap();
        assert!(spec.matches(&QtVersion::new(6, 8, 1)));
        assert!(!spec.matches(&QtVersion::new(6, 7, 3)));

        let range = VersionSpec::parse(">=6.5.0,<6.8.0").unwrap();
        assert!(range.matches(&QtVersion::new(6, 7, 3)));
        assert!(!range.matches(&QtVersion::new(6, 8, 0)));
    }
}
