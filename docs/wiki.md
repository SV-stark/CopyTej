# CopyTej Wiki Guide (v0.7.0)

> This document mirrors the recommended GitHub Wiki content for **CopyTej** (`SV-stark/CopyTej`). You can copy sections directly into your GitHub Wiki pages (`Home`, `Architecture`, `Transfer-Engine`, `Windows-Integration`, `Keyboard-Shortcuts`, `Building-and-Testing`).

---

## Home

**CopyTej** is a Pure Rust, single-instance Windows file transfer utility built on **GPUI Kit 1.0.0** with the **`gpui-fast 0.1.23` (DirectX 12)** backend. Default `gpui-pre`, `x11`, and `web-threads` features are disabled.

- **Current version:** `0.7.0`
- **Rust edition:** `2024` (MSVC target on Windows)
- **Database:** SQLite (`WAL` mode + `busy_timeout = 5000`) in `%APPDATA%\CopyTej\copytej.db`
- **IPC:** Single-instance Named Pipe server at `\\.\pipe\CopyTej` (1 MiB cap, `ERROR_PIPE_BUSY` retry)

---

## Architecture

```text
CopyTej/
├── app/                   # Pure Rust GPUI desktop app (copytej-app)
│   └── src/
│       ├── engine/        # TransferEngine, QueueManager, ConflictManager, hasher
│       ├── ipc/           # Named Pipe server/client (\\.\pipe\CopyTej)
│       ├── store/         # SQLite WAL persistence & TransferJobSummary queries
│       ├── ui/            # Modular GPUI Kit views
│       │   ├── mod.rs
│       │   ├── transfers.rs
│       │   ├── conflict_dialog.rs
│       │   ├── new_transfer.rs
│       │   ├── history.rs
│       │   └── settings.rs
│       ├── commands.rs    # rfd dialogs, HKCU context menu, CSV/JSON export
│       ├── interceptor.rs # Ctrl+Shift+V hotkey, Win11 tabs, opt-in Ctrl+V hook
│       └── lib.rs         # Process-lifetime Tokio runtime & GPUI bootstrap
└── shell-ext/             # Shell extension crate (copytej-shell)
```

### Runtime & UI Decoupling
- A single process-lifetime multi-threaded **Tokio** runtime is created at startup and passed explicitly via `tokio::runtime::Handle` into `QueueManager`, `pipe_server`, `interceptor`, and `CopyTejApp`.
- Background events flow from a `tokio::sync::broadcast` channel into an `async-channel` consumed inside GPUI (`cx.spawn`), handling `RecvError::Lagged` without dropping the bridge.
- OS dialogs (`rfd`), DB queries, directory walks (`jwalk`), and report exports run strictly off the UI thread.

---

## Transfer Engine

- **Hybrid small-file parallel worker pool:** Non-conflicting small copy files (`< 1 MB`) run concurrently via `tokio::sync::Semaphore` + `JoinSet` (`SMALL_FILE_CONCURRENCY = 4`) with rolling throughput calculation. Moves, conflicts, directories, and files `>= 1 MB` use the sequential pipeline.
- **Double-buffered streaming pipeline:** Recycled `64 KB – 4 MB` chunk buffers overlap reads and writes with pause/cancel responsiveness and up to 3 automatic retries on transient errors.
- **Atomic staging (`.copytej.part`):** Writes go to `.copytej.part` and commit atomically with Win32 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`. Partial files are length-validated on resume and removed on cancel.
- **Single-pass inline checksums:** Computes source hashes inside the copy loop across all 5 algorithms: **BLAKE3** (Rayon), **XXHash3**, **CRC32**, **MD5**, and **SHA-256**.
- **Symlink & NTFS junction safety:** `is_symlink_or_reparse` uses `std::fs::symlink_metadata` (checking `is_symlink()` and Windows `FILE_ATTRIBUTE_REPARSE_POINT`) and `jwalk::WalkDir::follow_links(false)` to skip links and prevent traversal loops.
- **ReFS block cloning & same-volume move:** Supports `FSCTL_DUPLICATE_EXTENTS_TO_FILE` reflinks on ReFS and instant same-volume renames after conflict resolution.
- **Debt-based global rate limiter:** Prevents chunk-size livelocks even when throttled below `8 MB/s`.
- **Smooth progress & ETA:** Feeds continuous `f32` percentages into GPUI Kit's animated `Progress` component, formats `ETA HH:MM:SS` for transfers over 1 hour, rounds remaining seconds upward, and displays explicit `Queued`, `Calculating…`, `Finalizing…`, and `Paused` states.

---

## Windows Integration

- **Explorer Interceptor (`Ctrl+Shift+V`):** Inspects `CF_HDROP` and `Preferred DropEffect` from the Windows clipboard, resolves the active Explorer/Desktop folder via COM (`IShellWindows` / `IWebBrowser2`), and starts transferring immediately.
- **Windows 11 multi-tab resolution:** Matches the active `ShellTabWindowClass` HWND against `IServiceProvider` → `IShellBrowser::GetWindow()` so transfers target the focused tab instead of the first tab.
- **Post-Cut clipboard cleanup:** Calls `EmptyClipboard()` after queuing an intercepted move (`DROPEFFECT_MOVE`) so a second paste does not reference moved source files.
- **Opt-in Explorer `Ctrl+V` hook:** Toggleable in **Settings** (`intercept_ctrl_v`, default `false`). Uses a minimal `WH_KEYBOARD_LL` hook active only when the foreground window is Explorer/Desktop and the clipboard contains `CF_HDROP`, posting a thread message so COM/I/O never runs inside the hook.
- **HKCU Context Menu:** Registers *"Copy with CopyTej"* and *"Move with CopyTej"* for files and directories without requiring Administrator privileges (`register_context_menu.ps1` also supports system-wide registration/unregistration).

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+1` | Active transfers tab |
| `Ctrl+2` / `Ctrl+N` | New transfer tab |
| `Ctrl+3` | History tab |
| `Ctrl+4` | Settings tab |
| `Up` / `Down` | Move selection in Active transfers or History |
| `Home` / `End` | Jump to first / last item |
| `Space` | Pause or resume selected active job |
| `Delete` | Cancel selected active job or delete selected history job |
| `Esc` | Dismiss status banner or close modal dialog |

---

## Settings & Persistence

Stored in SQLite `settings` table:

| Key | Values | Default |
| :--- | :--- | :--- |
| `theme_mode` | `system`, `light`, `dark` | `system` |
| `enable_atomic` | `true`, `false` | `true` |
| `intercept_ctrl_v` | `true`, `false` | `false` |
| `speed_limit_kbps` | integer (`0` = unlimited) | `0` |
| `auto_verify` | `true`, `false` | `true` |
| `hash_algorithm` | `Blake3`, `XxHash3`, `Crc32`, `Md5`, `Sha256` | `Blake3` |
| `enable_block_cloning` | `true`, `false` | `true` |

---

## Building & Testing

```powershell
# Run in development
cargo run -p copytej-app

# Lint (CI mode)
cargo clippy --workspace --all-targets -- -D warnings

# Run tests with nextest (or cargo test)
cargo nextest run --workspace
cargo test --workspace

# Build optimized release binary
cargo build --release -p copytej-app
```

CLI forwarding into the running instance:

```powershell
copytej-app.exe "C:\Path\To\File.zip" -d "D:\Destination"
copytej-app.exe -m "C:\Path\To\Folder" -d "D:\Destination"
```
