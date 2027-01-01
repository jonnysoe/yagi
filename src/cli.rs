use std::path::PathBuf;
use std::time::Instant;

use clap::{Args, Parser, Subcommand};

use crate::archives::{TargetConfig, resolve_qt_packages, resolve_tool_packages};
use crate::cache::{CachedModules, MetadataCache};
use crate::error::{Result, YagiError};
use crate::http::{DEFAULT_BASE_URL, HttpClient};
use crate::installer::run_installer;
use crate::log::Logger;
use crate::metadata::{ArchiveId, MetadataClient, get_arch_dir_name};
use crate::updater::update_qt_installation;
use crate::version::VersionSpec;
use crate::win::default_qt_install_dir;

const KNOWN_HOSTS: &[&str] = &[
    "windows",
    "windows_arm64",
    "all_os",
    "linux",
    "linux_arm64",
    "mac",
];

#[derive(Parser, Debug)]
#[command(
    name = "yagi",
    version,
    about = "Yet Another GUI Installer — aqt-compatible Qt installer for Windows",
    long_about = None
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Launch the GPUI graphical installer (default when no subcommand is given)
    Gui,
    /// Show version information
    Version,
    /// List available Qt versions, architectures, modules, or archives
    #[command(name = "list-qt")]
    ListQt(ListQtArgs),
    /// Install Qt SDK and modules
    #[command(name = "install-qt")]
    InstallQt(InstallQtArgs),
    /// List available Qt tools
    #[command(name = "list-tool")]
    ListTool(ListToolArgs),
    /// Install a Qt tool
    #[command(name = "install-tool")]
    InstallTool(InstallToolArgs),
}

#[derive(Args, Debug)]
pub struct ListQtArgs {
    /// Host OS (windows, windows_arm64, all_os) — defaults to windows
    pub host: Option<String>,
    /// Target SDK (desktop, android, winrt, wasm, qt) — defaults to desktop
    pub target: Option<String>,
    /// Filter versions by specification (e.g. "6.8" or ">=6.5,<6.9")
    #[arg(long)]
    pub spec: Option<String>,
    /// Print only the newest available version
    #[arg(long = "latest-version")]
    pub latest_version: bool,
    /// Print architectures available for a Qt version (or "latest")
    #[arg(long)]
    pub arch: Option<String>,
    /// Print modules available for <VERSION> <ARCHITECTURE>
    #[arg(long, num_args = 2, value_names = ["VERSION", "ARCHITECTURE"])]
    pub modules: Option<Vec<String>>,
    /// Print detailed module table for <VERSION> <ARCHITECTURE>
    #[arg(long = "long-modules", num_args = 2, value_names = ["VERSION", "ARCHITECTURE"])]
    pub long_modules: Option<Vec<String>>,
    /// Print archives available for <VERSION> <ARCHITECTURE> [MODULES...]
    #[arg(long, num_args = 2..)]
    pub archives: Option<Vec<String>>,
    /// Mirror base URL
    #[arg(short = 'b', long)]
    pub base: Option<String>,
    /// Connection/response timeout in seconds
    #[arg(long)]
    pub timeout: Option<f64>,
}

#[derive(Args, Debug)]
pub struct InstallQtArgs {
    /// Positional args: either `<VERSION_OR_SPEC> [ARCH]` or `<HOST> <TARGET> <VERSION_OR_SPEC> [ARCH]`
    #[arg(required = true, num_args = 1..=4)]
    pub positional: Vec<String>,
    /// Use MinGW/GCC toolchain instead of MSVC on Windows
    #[arg(long)]
    pub gcc: bool,
    /// Target output directory (defaults to SystemDrive\Qt if admin, else USERPROFILE\Qt)
    #[arg(short = 'O', long)]
    pub outputdir: Option<PathBuf>,
    /// Extra modules to install (or "all")
    #[arg(short = 'm', long, num_args = 1..)]
    pub modules: Option<Vec<String>>,
    /// Mirror base URL
    #[arg(short = 'b', long)]
    pub base: Option<String>,
    /// Connection/response timeout in seconds
    #[arg(long)]
    pub timeout: Option<f64>,
    /// Keep downloaded archives after installation
    #[arg(short = 'k', long)]
    pub keep: bool,
    /// Directory to store downloaded archives
    #[arg(short = 'd', long = "archive-dest")]
    pub archive_dest: Option<PathBuf>,
    /// Specific sub-archives to install
    #[arg(long, num_args = 1..)]
    pub archives: Option<Vec<String>>,
    /// Do not install base Qt package; only install --modules
    #[arg(long)]
    pub noarchives: bool,
    /// Print what would be downloaded and installed without doing it
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Args, Debug)]
pub struct ListToolArgs {
    /// Host OS (defaults to windows)
    pub host: Option<String>,
    /// Target SDK
    pub target: Option<String>,
    /// Tool name (e.g. tools_mingw, tools_ifw)
    pub tool_name: Option<String>,
    /// Long table display
    #[arg(short = 'l', long)]
    pub long: bool,
    /// Mirror base URL
    #[arg(short = 'b', long)]
    pub base: Option<String>,
    /// Timeout in seconds
    #[arg(long)]
    pub timeout: Option<f64>,
}

#[derive(Args, Debug)]
pub struct InstallToolArgs {
    /// Positional args: `<TOOL_NAME> [TOOL_VARIANT]` or `<HOST> <TARGET> <TOOL_NAME> [TOOL_VARIANT]`
    #[arg(required = true, num_args = 1..=4)]
    pub positional: Vec<String>,
    /// Target output directory
    #[arg(short = 'O', long)]
    pub outputdir: Option<PathBuf>,
    /// Mirror base URL
    #[arg(short = 'b', long)]
    pub base: Option<String>,
    /// Timeout in seconds
    #[arg(long)]
    pub timeout: Option<f64>,
    /// Keep downloaded archives
    #[arg(short = 'k', long)]
    pub keep: bool,
    /// Archive download destination
    #[arg(short = 'd', long = "archive-dest")]
    pub archive_dest: Option<PathBuf>,
    /// Dry run
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

pub fn format_version_banner() -> String {
    format!(
        "yagi (aqt-compatible) v{} on Windows [{}]",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    )
}

pub fn run_cli(cmd: Commands) -> Result<()> {
    let logger = Logger::stderr_only();
    match cmd {
        Commands::Gui => unreachable!("GUI is handled in main"),
        Commands::Version => {
            logger.info(format_version_banner());
            Ok(())
        }
        Commands::ListQt(args) => run_list_qt(args, &logger),
        Commands::InstallQt(args) => run_install_qt(args, &logger),
        Commands::ListTool(args) => run_list_tool(args, &logger),
        Commands::InstallTool(args) => run_install_tool(args, &logger),
    }
}

fn run_list_qt(args: ListQtArgs, logger: &Logger) -> Result<()> {
    let host = args.host.as_deref().unwrap_or("windows");
    if args.host.is_some() && args.target.is_none() {
        let targets = ArchiveId::targets_for_host(host)?;
        println!("{}", targets.join(" "));
        return Ok(());
    }
    let target = args.target.as_deref().unwrap_or("desktop");
    let archive_id = ArchiveId::new("qt", host, target)?;
    let base_url = args.base.as_deref().unwrap_or(DEFAULT_BASE_URL);
    let http = HttpClient::new(args.timeout.unwrap_or(30.0))?;
    let meta = MetadataClient {
        http: &http,
        base_url,
        logger,
    };

    if args.latest_version {
        let spec = args.spec.as_deref().map(VersionSpec::parse).transpose()?;
        let v = meta.fetch_latest_version(&archive_id, spec.as_ref())?;
        println!("{v}");
        return Ok(());
    }

    if let Some(ver_str) = args.arch.as_deref() {
        let v = meta.resolve_version(&archive_id, ver_str)?;
        let arches = meta.fetch_arches(&archive_id, &v)?;
        println!("{}", arches.join(" "));
        return Ok(());
    }

    if let Some(ref mods) = args.modules {
        let v = meta.resolve_version(&archive_id, &mods[0])?;
        let modules = meta.fetch_modules(&archive_id, &v, &mods[1])?;
        let names: Vec<String> = modules
            .iter()
            .map(|m| MetadataClient::extract_module_short_name(&m.name, &mods[1]))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if host == "windows" && target == "desktop" {
            let install_dir = default_qt_install_dir();
            let mut cache = MetadataCache::load(&install_dir);
            cache.modules_by_version.insert(
                v.to_string(),
                CachedModules {
                    arch: mods[1].clone(),
                    modules: names.clone(),
                },
            );
            let _ = cache.save(&install_dir);
        }
        println!("{}", names.join(" "));
        return Ok(());
    }

    if let Some(ref mods) = args.long_modules {
        let v = meta.resolve_version(&archive_id, &mods[0])?;
        let modules = meta.fetch_modules(&archive_id, &v, &mods[1])?;
        if host == "windows" && target == "desktop" {
            let names: Vec<String> = modules
                .iter()
                .map(|m| MetadataClient::extract_module_short_name(&m.name, &mods[1]))
                .collect();
            let install_dir = default_qt_install_dir();
            let mut cache = MetadataCache::load(&install_dir);
            cache.modules_by_version.insert(
                v.to_string(),
                CachedModules {
                    arch: mods[1].clone(),
                    modules: names,
                },
            );
            let _ = cache.save(&install_dir);
        }
        println!("{:<24} {:<32} {:<12} {:<14} {:<14}", "Module Name", "Display Name", "Release Date", "Download Size", "Installed Size");
        println!("{}", "-".repeat(100));
        for m in modules {
            let short = MetadataClient::extract_module_short_name(&m.name, &mods[1]);
            println!(
                "{:<24} {:<32} {:<12} {:<14} {:<14}",
                short, m.display_name, m.release_date, m.compressed_size, m.uncompressed_size
            );
        }
        return Ok(());
    }

    if let Some(ref arc_query) = args.archives {
        let v = meta.resolve_version(&archive_id, &arc_query[0])?;
        let arch = &arc_query[1];
        let mods: Vec<String> = arc_query[2..].to_vec();
        let include_base = mods.is_empty();
        let pkgs = resolve_qt_packages(
            &http,
            logger,
            base_url,
            &archive_id,
            &v,
            arch,
            &mods,
            None,
            include_base,
        )?;
        let names: Vec<&str> = pkgs.iter().map(|p| p.name.as_str()).collect();
        println!("{}", names.join(" "));
        return Ok(());
    }

    let spec = args.spec.as_deref().map(VersionSpec::parse).transpose()?;
    let groups = meta.fetch_versions(&archive_id, spec.as_ref())?;
    if spec.is_none() && host == "windows" && target == "desktop" {
        let mut fetched_desc: Vec<_> = groups.iter().flatten().cloned().collect();
        fetched_desc.sort();
        fetched_desc.reverse();
        let install_dir = default_qt_install_dir();
        let mut cache = MetadataCache::load(&install_dir);
        if cache.merge_newer_versions(&fetched_desc).is_some() {
            let _ = cache.save(&install_dir);
        }
    }
    for group in groups {
        let line: Vec<String> = group.iter().map(ToString::to_string).collect();
        println!("{}", line.join(" "));
    }
    Ok(())
}

fn parse_install_qt_positional(pos: &[String]) -> Result<(&str, &str, &str, Option<&str>)> {
    if KNOWN_HOSTS.contains(&pos[0].as_str()) {
        if pos.len() < 3 {
            return Err(YagiError::CliInput(
                "Expected: install-qt <HOST> <TARGET> <VERSION_OR_SPEC> [ARCH]".to_string(),
            ));
        }
        Ok((
            pos[0].as_str(),
            pos[1].as_str(),
            pos[2].as_str(),
            pos.get(3).map(String::as_str),
        ))
    } else {
        Ok((
            "windows",
            "desktop",
            pos[0].as_str(),
            pos.get(1).map(String::as_str),
        ))
    }
}

fn run_install_qt(args: InstallQtArgs, logger: &Logger) -> Result<()> {
    let start_time = Instant::now();
    logger.info(format_version_banner());

    let (host, target, ver_or_spec, explicit_arch) = parse_install_qt_positional(&args.positional)?;
    let archive_id = ArchiveId::new("qt", host, target)?;
    let base_url = args.base.as_deref().unwrap_or(DEFAULT_BASE_URL);
    let http = HttpClient::new(args.timeout.unwrap_or(30.0))?;
    let meta = MetadataClient {
        http: &http,
        base_url,
        logger,
    };

    let version = meta.resolve_version(&archive_id, ver_or_spec)?;
    let arch = meta.resolve_windows_arch(&archive_id, &version, explicit_arch, args.gcc)?;
    logger.info(format!("Resolved target: {host}/{target} {version} {arch}"));

    if args.noarchives && args.modules.is_none() {
        return Err(YagiError::CliInput(
            "When `--noarchives` is set, the `--modules` option is mandatory.".to_string(),
        ));
    }
    if args.noarchives && args.archives.is_some() {
        return Err(YagiError::CliInput(
            "Options `--archives` and `--noarchives` are mutually exclusive.".to_string(),
        ));
    }

    let modules = args.modules.unwrap_or_default();
    let mut subarchives = args.archives.clone();
    if let Some(ref mut sa) = subarchives {
        sa.extend(modules.iter().cloned());
    }

    let base_dir = args.outputdir.unwrap_or_else(default_qt_install_dir);
    let packages = resolve_qt_packages(
        &http,
        logger,
        base_url,
        &archive_id,
        &version,
        &arch,
        &modules,
        subarchives.as_deref(),
        !args.noarchives,
    )?;

    let temp_dir = tempfile::tempdir().map_err(|e| YagiError::Io {
        path: std::env::temp_dir(),
        source: e,
    })?;
    let archive_dest = match args.archive_dest {
        Some(p) => p,
        None if args.keep => PathBuf::from("."),
        None => temp_dir.path().to_path_buf(),
    };

    let qt_prefix = base_dir
        .join(version.dir_name())
        .join(get_arch_dir_name(host, &arch));

    run_installer(
        &packages,
        &base_dir,
        Some(&qt_prefix),
        &archive_dest,
        args.keep,
        args.dry_run,
        &http,
        logger,
        None,
    )?;

    if args.dry_run {
        return Ok(());
    }

    let nopatch = args.noarchives
        || subarchives
            .as_ref()
            .is_some_and(|sa| !sa.iter().any(|s| s == "qtbase"));
    if !nopatch {
        let cfg = TargetConfig {
            version,
            target: target.to_string(),
            arch,
            os_name: host.to_string(),
        };
        update_qt_installation(&cfg, &base_dir, logger)?;
    }

    logger.info("Finished installation");
    logger.info(format!(
        "Time elapsed: {:.8} second",
        start_time.elapsed().as_secs_f64()
    ));
    Ok(())
}

fn run_list_tool(args: ListToolArgs, logger: &Logger) -> Result<()> {
    let host = args.host.as_deref().unwrap_or("windows");
    if args.host.is_some() && args.target.is_none() {
        let targets = ArchiveId::targets_for_host(host)?;
        println!("{}", targets.join(" "));
        return Ok(());
    }
    let target = args.target.as_deref().unwrap_or("desktop");
    let archive_id = ArchiveId::new("tools", host, target)?;
    let base_url = args.base.as_deref().unwrap_or(DEFAULT_BASE_URL);
    let http = HttpClient::new(args.timeout.unwrap_or(30.0))?;
    let meta = MetadataClient {
        http: &http,
        base_url,
        logger,
    };

    if let Some(tool_name) = args.tool_name.as_deref() {
        let variants = meta.fetch_tool_variants(&archive_id, tool_name)?;
        if args.long {
            println!("{:<32} {:<24} {:<12} {:<32}", "Tool Variant Name", "Version", "Release Date", "Display Name");
            println!("{}", "-".repeat(104));
            for (_, v) in variants {
                println!(
                    "{:<32} {:<24} {:<12} {:<32}",
                    v.name, v.full_version, v.release_date, v.display_name
                );
            }
        } else {
            let names: Vec<String> = variants.into_iter().map(|(_, v)| v.name).collect();
            println!("{}", names.join(" "));
        }
    } else {
        let tools = meta.fetch_tools(&archive_id)?;
        println!("{}", tools.join(" "));
    }
    Ok(())
}

fn run_install_tool(args: InstallToolArgs, logger: &Logger) -> Result<()> {
    let start_time = Instant::now();
    logger.info(format_version_banner());

    let pos = &args.positional;
    let (host, target, tool_name, tool_variant) = if KNOWN_HOSTS.contains(&pos[0].as_str()) {
        if pos.len() < 3 {
            return Err(YagiError::CliInput(
                "Expected: install-tool <HOST> <TARGET> <TOOL_NAME> [TOOL_VARIANT]".to_string(),
            ));
        }
        (
            pos[0].as_str(),
            pos[1].as_str(),
            pos[2].as_str(),
            pos.get(3).map(String::as_str),
        )
    } else {
        (
            "windows",
            "desktop",
            pos[0].as_str(),
            pos.get(1).map(String::as_str),
        )
    };

    let archive_id = ArchiveId::new("tools", host, target)?;
    let base_url = args.base.as_deref().unwrap_or(DEFAULT_BASE_URL);
    let http = HttpClient::new(args.timeout.unwrap_or(30.0))?;
    let base_dir = args.outputdir.unwrap_or_else(default_qt_install_dir);

    let packages = resolve_tool_packages(&http, logger, base_url, &archive_id, tool_name, tool_variant)?;

    let temp_dir = tempfile::tempdir().map_err(|e| YagiError::Io {
        path: std::env::temp_dir(),
        source: e,
    })?;
    let archive_dest = match args.archive_dest {
        Some(p) => p,
        None if args.keep => PathBuf::from("."),
        None => temp_dir.path().to_path_buf(),
    };

    run_installer(
        &packages,
        &base_dir,
        None,
        &archive_dest,
        args.keep,
        args.dry_run,
        &http,
        logger,
        None,
    )?;

    if !args.dry_run {
        logger.info("Finished installation");
        logger.info(format!(
            "Time elapsed: {:.8} second",
            start_time.elapsed().as_secs_f64()
        ));
    }
    Ok(())
}
