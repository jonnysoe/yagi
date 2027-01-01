# YAGI — Yet Another GUI Installer for Qt

`yagi` is a native Rust CLI and GUI application that provides [aqtinstall](https://github.com/miurahr/aqtinstall)-compatible CLI and a GPU-accelerated GUI powered by [GPUI](https://gpui.rs) in a single binary.
<p align="center">
  <img src="./yagi.svg" alt="Yagi" width="128" height="128">
</p>
The image is a silhoutte of All Might's (actual name is Toshinori Yagi) head, while being colored in Qt's green.

## Features

- **Single binary for CLI & GUI**: Run `yagi` (or `yagi gui`) for the GPUI graphical installer, or pass subcommands (`list-qt`, `install-qt`, `list-tool`, `install-tool`) for `aqt`-compatible CLI usage.
- **Smart Windows defaults**:
  - Installs to `%SystemDrive%\Qt\` when running with administrator privileges, or `%USERPROFILE%\Qt\` otherwise (override with `-O` / `--outputdir`).
  - Defaults to MSVC toolchains on Windows; pass `--gcc` in CLI mode to install MinGW/GCC instead.
- **Multi-threaded download & extraction**:
  - Downloads packages concurrently using a shared worker pool sized to `NUMBER_OF_PROCESSORS` (`available_parallelism`), with each package downloaded single-threaded and SHA-256 verified.
  - Extracts `.7z` archives concurrently in pure Rust (`sevenz-rust2`) across the worker pool.
  - Automatically patches `qt.conf`, `qtenv2.bat`, `qmake.exe`, `.pc`, and `.prl` files.

## Quick Start

### Build from source

```powershell
cargo build --release
```

The compiled binary will be at `target\release\yagi.exe`.

### Launch the GUI

```powershell
.\target\release\yagi.exe
```

In the GUI:
1. Pick a Qt version from the dropdown list.
2. Adjust module checkboxes (`core`, `qt5compat`, `qtshadertools`, and `qtcharts` are enabled by default).
3. Click **Install** and monitor verbose output and package progress.

### CLI Examples

List available Qt versions on Windows:

```powershell
yagi list-qt windows desktop
```

List available modules for Qt 6.13.0 MSVC:

```powershell
yagi list-qt windows desktop --modules 6.13.0 win64_msvc2022_64
```

Install Qt 6.13.0 (MSVC by default) with extra modules:

```powershell
yagi install-qt 6.13.0 -m qt5compat qtshadertools qtcharts
```

Install Qt using full `aqt`-style arguments:

```powershell
yagi install-qt windows desktop 6.13.0 win64_msvc2022_64 -O C:\Qt -m qtcharts
```

Install the MinGW/GCC variant on Windows:

```powershell
yagi install-qt 6.13.0 --gcc
```

Dry-run to inspect packages before downloading:

```powershell
yagi install-qt 6.13.0 --dry-run
```

## License

MIT — see [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
