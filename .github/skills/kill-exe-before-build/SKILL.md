---
name: kill-exe-before-build
description: Always terminate any running yagi.exe process before editing source files or recompiling on Windows. Use before making code changes, running cargo build, cargo run, cargo test, or launching the executable in this repository.
---

# Kill Running Executable Before Editing and Recompiling

On Windows, a running `yagi.exe` process locks the binary on disk (`target\debug\yagi.exe` or `target\release\yagi.exe`). If it is still running when recompiling, the linker will fail with a file-in-use / `Access is denied` error, or you may end up testing a stale binary.

## Required Workflow

1. **Before editing or recompiling**, check for any running `yagi` processes and stop them by PID:

   ```powershell
   Get-Process yagi -ErrorAction SilentlyContinue | ForEach-Object { Stop-Process -Id $_.Id -Force }
   ```

   *(Note: Always stop processes by specific PID using `Stop-Process -Id <PID>` rather than name-based flags like `Stop-Process -Name` or `taskkill /IM`.)*

2. **Make your code edits.**

3. **Before running `cargo build`, `cargo build --release`, `cargo run`, or `cargo test`**, run the check-and-kill command again if there is any chance `yagi.exe` was launched in the meantime, then proceed with compilation.
