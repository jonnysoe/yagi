---
name: dual-cli-gui-windows
description: Build a single Windows Rust executable that supports both synchronous CLI subcommands and a console-free GUI when launched from an icon. Use when combining a CLI and GUI in one binary on Windows without breaking shell behavior or leaving a stray console in release builds.
---

# Single Windows Executable for Both CLI and GUI

Use this workflow when a Rust binary on Windows must act as both a synchronous CLI tool and a GUI application without shipping two separate executables.

## Why Not `windows_subsystem = "windows"`?

Do **not** set `#![windows_subsystem = "windows"]` on a dual CLI + GUI binary:

- `cmd.exe` and PowerShell treat `IMAGE_SUBSYSTEM_WINDOWS_GUI` executables as asynchronous GUI apps and immediately return to the shell prompt without waiting for the CLI command to finish or returning its exit code cleanly.
- Even calling `AttachConsole(ATTACH_PARENT_PROCESS)` cannot fix the shell returning early or interleaving its prompt with your CLI output.

Instead, keep the default **console subsystem** (`IMAGE_SUBSYSTEM_WINDOWS_CUI`) and detach from the console at runtime only when launching the GUI from a newly spawned console.

## Behavior Matrix

| Build | Launch Method | Console Behavior |
|---|---|---|
| Release | Double-click icon / Explorer / shortcut | `GetConsoleProcessList` returns `1` -> `FreeConsole()` closes the spawned console |
| Release | Run GUI from existing terminal (`app.exe` / `app.exe gui`) | `GetConsoleProcessList` returns `> 1` -> parent terminal is left intact |
| Release | Run CLI subcommand (`app.exe --help`, `app.exe <cmd>`) | Runs synchronously with full stdout/stderr, piping, and exit codes |
| Debug | Any | Detach is skipped (`#[cfg(not(debug_assertions))]`) so the console is retained for debugging |

## 1. Add Windows Console Dependency

In `Cargo.toml`, add `Win32_System_Console` to `windows-sys` under the Windows target table:

```toml
[target.'cfg(target_os = "windows")'.dependencies]
windows-sys = { version = "0.59", features = [
    "Win32_System_Console",
] }
```

## 2. Add `detach_console_if_owned`

In your Windows helper module (e.g., `src/win.rs`), gate the imports with `#[cfg(not(debug_assertions))]` so debug builds do not emit unused-import warnings:

```rust
#[cfg(not(debug_assertions))]
use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};

/// Detaches from the console if this process is the sole process attached to it
/// (e.g., when launched directly by clicking the executable icon).
/// In debug builds this is a no-op so the console remains available for debugging.
pub fn detach_console_if_owned() {
    #[cfg(not(debug_assertions))]
    // SAFETY: Win32 console query on the current process; `pids` has capacity 2 matching `lpdwProcessCount`.
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        if count == 1 {
            FreeConsole();
        }
    }
}
```

## 3. Detach Only on the GUI Branch in `main.rs`

Parse CLI arguments **first** so `--help`, `--version`, parse errors, and CLI subcommands print normally to the console. Call `detach_console_if_owned()` only before launching the GUI:

```rust
fn main() {
    let cli = Cli::parse();
    match cli.command {
        None | Some(Commands::Gui) => {
            #[cfg(target_os = "windows")]
            win::detach_console_if_owned();
            gui::launch_gui();
        }
        Some(cmd) => {
            if let Err(err) = run_cli(cmd) {
                eprintln!("ERROR: {err}");
                std::process::exit(1);
            }
        }
    }
}
```

## 4. Avoid `println!` / `eprintln!` in GUI Mode

After `FreeConsole()`, unredirected `stdout`/`stderr` handles are invalid on Windows, and Rust's `println!`/`eprintln!` macros panic on write errors. Ensure the GUI path routes logs to an in-app logger or callback rather than writing to standard output/error.

## 5. Verify

1. Build both profiles and confirm zero warnings:
   ```powershell
   cargo build
   cargo build --release
   ```
2. Verify synchronous CLI execution in the terminal:
   ```powershell
   .\target\release\<binary>.exe --help
   ```
3. Launch `target\release\<binary>.exe` from Explorer (or `Start-Process target\release\<binary>.exe`) and confirm the GUI opens without leaving a console window.
