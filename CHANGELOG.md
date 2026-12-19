# Changelog

All notable changes to the CopyTej project will be documented in this file. This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [0.7.2] - 2026-12-19

### Performance Fast Paths & Benchmarks
* **Small-File Fast Path (`<= 256 KB`):** Added single-pass synchronous read/write fast path in `copy_file_chunked` reusing the open file handle for timestamps and skipping redundant `SetFileAttributesW` for default `FILE_ATTRIBUTE_ARCHIVE`. Eliminates Tokio task/channel overhead for small files.
* **Large-File Fast Path (Unthrottled, Unhashed):** Delegated fresh unhashed/unthrottled large file copies to `std::fs::copy` (kernel-tuned Win32 `CopyFileExW`) while keeping atomic `.copytej.part` staging + `MoveFileExW`. Reused the open destination handle (`into_std().await`) for timestamps on the chunked streaming path.
* **Higher Small-File Concurrency:** Raised `SMALL_FILE_CONCURRENCY` from `4` to `8`.
* **Measured SSD Benchmarks (`D:\` → `E:\`, `--release`):**
  * `512 MB` single file (atomic, no verify): `0.760s` → **`0.252s` (`2,029.6 MB/s`)** — faster than Robocopy (`0.300s`) and Windows `cmd copy` (`0.311s`).
  * `512 MB` single file (atomic + inline `BLAKE3`): `0.878s` → **`0.654s` (`782.9 MB/s`)**.
  * `1,000 × 16 KB` small files (atomic, parallel ×8): `7.154s` (seq) / `1.370s` (×4) → **`0.756s` (`1,324 files/s`)** — **9.5× faster** than sequential baseline.
* **Docs & GitHub Pages:** Replaced placeholder benchmark figures in `README.md` and `docs/index.html` with the measured `D:\` → `E:\` results.

### UI Responsiveness & Header Polish
* **Eliminated Click Lag & Event Floods:** Batch-drained `event_rx` in `app/src/ui/mod.rs`, gated `cx.notify()` on real visible state changes (ignoring unused `FileProgress` events), and throttled `copy_small_files_batch` emissions to every `100ms`.
* **Zero UI-Thread Blocking Writes:** Added `save_setting_bg` and moved all SQLite writes (`set_setting`, `delete_job`, `clear_history`) and Explorer context menu registry calls onto `cx.background_executor()`.
* **Cleaner Header:** Removed the `gpui-fast DX12` badge from the application header.

---

## [0.7.1] - 2026-12-19

### Velopack Installer, Auto-Updates & Multi-Theme Support
* **Replaced `cargo-dist` / WiX with Velopack:** Removed `dist-workspace.toml`, `.github/workflows/release.yml`, `app/wix/`, and `[package.metadata.wix]`. Added `.github/workflows/velopack.yml` to build and publish zero-admin per-user `CopyTej-win-Setup.exe`, `CopyTej-win-Portable.zip`, and delta `.nupkg` update feeds on tagged releases.
* **Built-In Auto-Update (`velopack 1.2.161`):** Added `VelopackApp::build().run()` lifecycle hook at startup in `app/src/main.rs` and an **Updates** card in Settings with off-UI-thread **Check for updates** and **Download & restart** actions via `GithubSource` + `UpdateManager`.
* **6 Distinct Theme Presets:** Added `app/src/ui/themes.rs` with `System` / `Light` / `Dark` plus **Tokyo Night**, **Catppuccin**, **Nord**, **Gruvbox**, and **Solarized** palettes, rendered with live color swatches in Settings and persisted in SQLite (`theme_mode`).

---

## [0.7.0] - 2026-12-19

### Pure Rust Workspace & GPUI Kit 1.0.0 Upgrade
* **Removed Tauri Leftovers:** Deleted unused Tauri/React/Vite config, source, and build artifacts (`package.json`, `src/`, `dist/`, `node_modules/`, `tauri.conf.json`, `capabilities/`, `gen/`, `build.rs`, `public/tauri.svg`, `public/vite.svg`), renamed `src-tauri/` to `app/`, and updated workspace, script, and editor references.
* **Upgraded to `gpui-kit 1.0.0` (`gpui-fast 0.1.23` only):** Disabled default features to drop `gpui-pre`, `x11`, and `web-threads` while enabling `gpui-fast`, `component`, and `assets` (adding `gpui-fast-d3d11 v0.1.23`). Updated `open_window` for `'static` closure ownership, added `.with_assets(gpui_kit::assets::Assets)`, and logged window-open errors with `.detach_and_log_err(cx)`.

### UI Architecture & Design Improvements
* **Modular UI Structure:** Split the monolithic `ui.rs` into focused feature modules under `app/src/ui/` (`mod.rs`, `transfers.rs`, `conflict_dialog.rs`, `new_transfer.rs`, `history.rs`, `settings.rs`).
* **Native GPUI Kit Components & Polish:** Replaced hand-rolled controls with `TabBar`/`Tab`, `Progress`, `Switch`, and `Alert::banner`, added semantic badge colors for `JobStatus`, disabled inapplicable actions (`Clear`, `Clear history`), switched repeated controls to allocation-free `(&str, u64)` `ElementId`s, fixed scrolling containers, and updated interface copy to sentence case with proper `…` ellipses.
* **Modal Side-by-Side Conflict Dialog:** Upgraded conflict resolution to a real `Dialog` overlay (`window.open_dialog`) with Source vs. Destination comparison cards showing *Larger / Smaller / Same size* and *Newer / Older / Same date* badges, wired `Overwrite older` and `Skip same`, and kept an inline **Resolve…** banner if dismissed with `Esc`.
* **History Master–Detail Inspector:** Added a resizable split view (`h_resizable` / `resizable_panel`) loading full `TransferJob` details off the UI thread, displaying per-file status, checksum match/mismatch, errors, **Export CSV…**, **Export JSON…**, **Delete**, and one-click **Retry failed (N)**.
* **Keyboard-First Navigation & Theme Switcher:** Added `actions!` and `bind_keys` (`Ctrl+1..4`, `Ctrl+N`, `Up`/`Down`/`Home`/`End`, `Space`, `Delete`, `Esc`), plus a persisted **System / Light / Dark** appearance switcher in Settings (`theme_mode`).

### Transfer Engine Enhancements
* **Hybrid Small-File Parallel Worker Pool:** Added `copy_small_files_batch` (`tokio::sync::Semaphore` + `JoinSet`, `< 1 MB`, concurrency `4`) for non-conflicting small copy files while keeping moves, conflicts, directories, and large files on the sequential path.
* **Single-Pass Inline `CRC32` Hashing:** Added inline `crc32_hasher` inside `copy_file_chunked` and mapped `"Crc32"` in `run_job`, completing single-pass source hashing across all 5 algorithms (`BLAKE3`, `XXHash3`, `CRC32`, `MD5`, `SHA-256`).
* **Symlink & NTFS Reparse Point Safety:** Added `is_symlink_or_reparse` using `std::fs::symlink_metadata` (checking `is_symlink()` and Windows `FILE_ATTRIBUTE_REPARSE_POINT`) and enabled `jwalk::WalkDir::follow_links(false)` to prevent symlink loops and unintended traversal during job scanning.
* **Windows 11 Integration & Progress/ETA Polish:** Added active tab resolution (`ShellTabWindowClass` + `IShellBrowser::GetWindow()`), post-Cut clipboard cleanup (`EmptyClipboard`), and an opt-in Explorer-scoped `Ctrl+V` hook (`WH_KEYBOARD_LL`, default off) toggleable in Settings. Passed continuous `f32` percentages into `Progress`, extracted `format_eta` (`HH:MM:SS` support, ceiling rounding, explicit job states), reported rolling speed during small-file batches, and sourced the header version badge from `env!("CARGO_PKG_VERSION")`.

---

## [0.6.0] - 2026-12-01

### Runtime & Transfer Engine Reliability
* **Persistent Multi-Threaded Tokio Runtime:** Owned a single process-lifetime Tokio runtime at startup and propagated `tokio::runtime::Handle` explicitly into `QueueManager`, `pipe_server`, `interceptor`, and `CopyTejApp`, eliminating reactor panics across GPUI and Win32 threads.
* **Debt-Based Global Rate Limiter:** Replaced the token-bucket spin-loop with a debt-based token bucket so large chunks (e.g., 4 MB buffers) never livelock when throttled below 8 MB/s.
* **Atomic Staging & Resume Safety:** Kept `.copytej.part` staging consistent across resumes, validated partial file lengths before seeking to prevent sparse zero-filled holes, cleaned up `.copytej.part` on cancel, and directed ReFS block cloning onto the staging path with pre-sized destinations.
* **Safe Streaming Hashing:** Replaced `unsafe` `memmap2` file mapping with safe 1 MB buffered streaming across BLAKE3 (Rayon), XXHash3, CRC32, MD5, and SHA-256.
* **Queue & Conflict State Machine:** Added `CopyError::Paused` so paused jobs yield the queue cleanly without blocking subsequent jobs, added `cancel_job_conflicts` to unblock conflict prompts on pause/cancel, moved same-volume move renames *after* conflict resolution, fixed rename progress accounting, and propagated per-file failures to job status.

### SQLite & UI Performance
* **Transactional SQLite & `started_at` Fix:** Wrapped `insert_job` in a single SQLite transaction with prepared statements, added `PRAGMA busy_timeout = 5000`, added `mark_job_started` to persist `started_at` and fix history ordering, and replaced N+1 active/history queries with single-query `TransferJobSummary` projections.
* **Event-Driven, Non-Blocking GPUI (`gpui-kit 0.12.0` + `gpui-fast 0.1.20`):** Removed the 500ms synchronous DB polling loop, handled `RecvError::Lagged` without dropping the event bridge, moved `rfd` file/folder/export dialogs off the UI thread, wired `enable_atomic` persistence, surfaced real queue errors, and connected the Explorer Interceptor badge to live status.

### Windows IPC, Explorer Integration & Release CI
* **Hardened Named Pipe IPC:** Added a 1 MiB payload cap (`MAX_PIPE_PAYLOAD_BYTES`), `ERROR_PIPE_BUSY` retry backoff for concurrent Explorer launches, multi-file `ConfigureNew` deduplication, and cold-start `--dest` queueing.
* **Unified Context Menu & Pure-Rust CI / `cargo-dist` MSI:** Unified HKCU Copy + Move context menu registration (and fixed `register_context_menu.ps1`), migrated `.github/workflows/build.yml` to pure Cargo (`clippy`, `test`, `build`), and added `cargo-dist` (`v0.34.0`) Windows MSI release automation in `.github/workflows/release.yml`.

---

## [0.5.0] - 2026-11-04

### Added & Architecture Overhaul
* **Pure Rust Desktop Application (`gpui-kit` + `gpui-fast`):** Completely eliminated Tauri v2, Chromium/Webview2 runtime, Node.js, and React. Powered by `gpui-kit` (0.9.0) with DirectX 12 hardware acceleration (`gpui-fast`), slashing memory consumption, eliminating IPC bridge latency, and delivering butter-smooth 120+ FPS native desktop UI rendering.
* **Windows Explorer Interceptor (`Ctrl+Shift+V`):** Built-in background hotkey listener registering `Ctrl+Shift+V`. Inspects clipboard `CF_HDROP` data and auto-resolves the active Explorer target directory via COM `IShellWindows` / `IWebBrowser2` automation (with desktop `Progman` / `WorkerW` fallback) to initiate high-speed transfers instantly without manual path entry.
* **Atomic Writes & Staging (`.copytej.part`):** Inspired by `xcp` and `parcopy`, transfers write to temporary `.copytej.part` files and finalize via Win32 atomic `MoveFileExW` (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`) after full size and checksum verification. Guarantees zero half-written or corrupt files even during system crash or power interruption.
* **Pure Rust Dialogs (`rfd`):** Integrated native Windows file and directory pickers and report export dialogs via `rfd` (Rust File Dialogs), removing all external plugin dependencies.
* **Native Context Menu Integration:** Retained direct registry registration/unregistration for Windows Explorer right-click context menu commands.

### Changed & Performance
* **Cargo Dependencies & Lockfile Refresh:** Ran workspace-wide `cargo update` locking to latest stable releases across `windows` (0.62), `blake3` (1.8), `rusqlite` (0.41), and `uuid` (1.29).
* **Decoupled Architecture:** Replaced webview event emitters with unified async broadcast channels (`tokio::sync::broadcast` and `async-channel`), providing complete separation of concerns between transfer engine and GPUI UI.
* **Strict Quality Verification:** 100% compliant with `cargo fmt`, clean `cargo clippy --workspace --all-targets -- -D warnings` with zero warnings, and passing all unit tests.

---

## [0.4.6] - 2026-09-15

### Performance & Memory Optimizations
* **Channel Buffer Recycling:** Implemented bounded channel-based buffer pooling (`tx_recycle` / `rx_recycle`) in the double-buffered streaming copy pipeline, eliminating repetitive per-chunk heap allocations during large file transfers.
* **Throttled SQLite & IPC Updates:** Rate-limited file progress database updates (`update_file_progress`) and Tauri IPC emissions (`transfer://file-progress`) to 200 ms intervals and upon completion, eliminating lock contention and webview message saturation on high-throughput NVMe drives.
* **Non-Blocking Queue Ingestion:** Wrapped recursive directory scanning (`jwalk::WalkDir`), disk space checks, and filesystem metadata inspection in `tokio::task::spawn_blocking` to prevent blocking the async Tokio runtime during job addition.
* **Sequential Queue Processing:** Enforced sequential transfer processing in the queue manager to avoid simultaneous I/O contention and disk thrashing.

### Safety & Code Hardening
* **Rust 2024 Hardening & Panic Elimination:** Removed unsafe `.unwrap()` calls in database UUID parsing, status serialization, and path stem/parent resolution.
* **Unsafe Code Documentation:** Added strict `// SAFETY:` rationale comments across all Windows FFI routines (`SetFileAttributesW`, `DeviceIoControl`) and memory-mapped file operations.
* **Clippy Cleanliness:** Resolved all Clippy warnings across the workspace, including collapsed `if let` chains, manual flatten iterators, and implemented `Default` for `TransferEngine` and `ConflictManager`.

---

## [0.4.0] - 2026-07-22

### Added
* **Zero-Copy Memory Mapping (`memmap2`):** Implemented zero-copy kernel memory mapping for large file checksum calculations (Blake3, XXHash3, SHA256, MD5, CRC32).
* **Hardware SIMD CRC32 Hashing (`crc32fast`):** Added hardware-accelerated CRC32 checksum support matching TeraCopy `.sfv` manifest verification.
* **Parallel Directory Traversal (`jwalk`):** Replaced single-threaded folder walking with multi-threaded parallel directory scanning for up to 10x faster queue building.
* **Safe Windows UNC Path Normalization (`dunce`):** Eliminates 260-character `MAX_PATH` truncation issues without injecting unnecessary `\\?\` prefixes on short paths.
* **Destination Disk Space Validation (`sysinfo`):** Automatically verifies destination volume available disk space prior to job execution.
* **Structured Error Handling & Telemetry (`thiserror`, `tracing`):** Replaced untyped string errors with domain-specific `CopyError` enums and initialized structured diagnostic logging.
* **Sequential Database Primary Keys (`uuid` v7):** Upgraded database primary keys to time-ordered UUID v7 to eliminate SQLite B-tree index fragmentation.
* **SQLite WAL & Sync Optimization:** Configured `PRAGMA journal_mode = WAL;` and `PRAGMA synchronous = NORMAL;` for high-throughput database concurrency.
* **Typed Win32 API Refactoring:** Replaced manual raw C-style FFI declarations with safe typed bindings from the `windows` crate.

---

## [0.2.0] - 2026-07-04

### Added
* **NTFS/ReFS Block Cloning (Copy-on-Write Reflinks):** Implemented native Windows `DeviceIoControl` hook (`FSCTL_DUPLICATE_EXTENTS_TO_FILE`). Same-drive transfers on supported file systems copy instantly (0ms) and use 0 extra bytes.
* **Asynchronous Double-Buffering:** Overhauled copying pipeline using bounded Tokio channels, overlapping file reads and writes.
* **Smart Overwrite Rules:** Added logical rules for *Overwrite Older* (modified date comparison) and *Skip Same Size & Date* (duplicate skipping).
* **Metadata & Attribute Copying:** Full timestamp copying (Creation/Birth, Modified, and Access) and Windows file attributes (Hidden, System, Archive, Read-Only) via inline Win32 FFI.
* **Legacy Hash Verification:** Added MD5 and SHA-256 streaming hashing in addition to Blake3 and XXHash3.
* **I/O Pipeline Flow:** Interactive topology flow graph showing real-time read/write stages, buffer states, and verification nodes.

### Changed
* **Windows Fluent UI Redesign:** Replaced neon glassmorphic overlays and fonts with flat Segoe UI, solid dark gray panels, and standard Windows green/blue control designs to resemble a clean, native desktop application.
* **Performance Enhancements:** Refactored database locking mechanisms to avoid nested deadlocks on heavy queue loops.
* **Reactor Safety:** Replaced raw async spawners in initialization hooks with tauri-managed async runtimes to ensure safe, panic-free startup.

---

## [0.1.0] - 2026-07-04

### Added
* Initial boilerplate setup with Tauri v2, React, TypeScript, and SQLite.
* Same-drive Move folder rename optimization.
* Named pipe client/server (`\\.\pipe\CopyTej`) single-instance forwarding logic.
* native PowerShell file and directory pickers.
