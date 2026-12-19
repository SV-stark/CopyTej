<div align="center">

# CopyTej — High-Performance File Transfer Utility

<p align="center">
  <img src="public/logo.png" alt="CopyTej Logo" width="160" />
</p>

**A blazing-fast, single-instance Windows file transfer utility built in Pure Rust with GPUI (`gpui-kit 1.0.0` + `gpui-fast 0.1.23` DirectX 12).**  
*Modern hardware-accelerated alternative to TeraCopy and UltraCopier, engineered for high local and network transfer throughput, atomic crash-safe writes, and native Windows Explorer integration.*

---

[![Build & Test](https://github.com/SV-stark/CopyTej/actions/workflows/build.yml/badge.svg)](https://github.com/SV-stark/CopyTej/actions/workflows/build.yml)
[![Latest Release](https://img.shields.io/github/v/release/SV-stark/CopyTej?label=Download%20Setup&logo=windows&style=flat-square)](https://github.com/SV-stark/CopyTej/releases/latest)
[![Webpage](https://img.shields.io/badge/Webpage-CopyTej%20Site-blue?logo=githubpages&style=flat-square)](https://sv-stark.github.io/CopyTej/)
[![Wiki](https://img.shields.io/badge/Docs-Wiki%20Guide-informational?style=flat-square)](docs/wiki.md)

</div>

---

## Key Features (v0.7.2)

* **Pure Rust DirectX 12 UI (`gpui-kit 1.0.0` + `gpui-fast 0.1.23`):** Default `gpui-pre`, `x11`, and `web-threads` features are disabled—only `gpui-fast`, `component`, and `assets` are enabled. Modular UI under `app/src/ui/` with native `TabBar`, `Progress`, `Switch`, `Alert`, `Dialog`, and `h_resizable` components.
* **Hybrid Small-File Parallel Worker Pool:** Copies non-conflicting small files (`< 1 MB`) concurrently (4 workers via Tokio `Semaphore` + `JoinSet`) with rolling throughput reporting, while keeping large files, moves, conflicts, and directories on the sequential pipeline.
* **Single-Pass Inline Checksum Verification:** Computes source hashes **inline** inside the copy loop across all 5 algorithms—**BLAKE3** (Rayon), **XXHash3**, **CRC32**, **MD5**, and **SHA-256**—cutting verification read I/O in half.
* **Symlink & NTFS Reparse Point Safety:** Uses `std::fs::symlink_metadata` (checking `is_symlink()` and Windows `FILE_ATTRIBUTE_REPARSE_POINT`) and `jwalk::WalkDir::follow_links(false)` to prevent infinite loops and accidental traversal across junctions.
* **Atomic Staging (`.copytej.part`) & `MoveFileExW`:** Writes stage into `.copytej.part` and atomically commit (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`) after verification, with safe resume and automatic cleanup on cancel.
* **NTFS/ReFS Block Cloning & Same-Volume Move:** Supports `FSCTL_DUPLICATE_EXTENTS_TO_FILE` reflinks on ReFS and instant same-volume `Move` renames after conflict resolution.
* **Double-Buffered Pipeline & Debt-Based Rate Limiter:** Adaptive `64 KB – 4 MB` buffer pooling with auto-retry (up to 3 attempts), source size-change validation, and smooth global bandwidth throttling even below `8 MB/s`.
* **Modal Side-by-Side Conflict Dialog:** Compares Source vs. Destination with *Larger / Smaller / Same size* and *Newer / Older / Same date* badges, supporting `Overwrite`, `Overwrite older`, `Skip same`, `Skip`, `Auto rename`, `Overwrite all`, and `Skip all`.
* **History Master–Detail Inspector & Retry Failed:** Resizable split pane loading per-file details, checksum match/mismatch, and errors off the UI thread, with **Export CSV…**, **Export JSON…**, **Delete**, and one-click **Retry failed (N)**.
* **Velopack Setup & Auto-Updates:** Ships zero-admin per-user `CopyTej-win-Setup.exe`, `CopyTej-win-Portable.zip`, and delta `.nupkg` updates via GitHub Actions (`.github/workflows/velopack.yml`). Built-in **Check for updates** / **Download & restart** in Settings (no `.deb` or `.tar.gz`).
* **6 Distinct Theme Presets:** `System` / `Light` / `Dark` plus **Tokyo Night**, **Catppuccin**, **Nord**, **Gruvbox**, and **Solarized** with live color swatches, persisted in SQLite.
* **Smooth Progress & Accurate ETA:** Continuous `f32` progress values fed into GPUI Kit's animated `Progress` bar, `HH:MM:SS` formatting for transfers over an hour, ceiling rounding, and explicit `Queued` / `Calculating…` / `Finalizing…` / `Paused` states.
* **Windows 11 Explorer Integration:**
  * Global `Ctrl+Shift+V` interceptor resolving the **active Windows 11 tab** (`ShellTabWindowClass` + `IShellBrowser::GetWindow()`).
  * Post-Cut clipboard cleanup (`EmptyClipboard`) after queuing an intercepted move.
  * Optional, off-by-default Explorer-scoped **`Ctrl+V` hook** (`WH_KEYBOARD_LL`) toggleable in Settings.
  * Native HKCU Copy & Move right-click context menu registration (no Admin required) and single-instance Named Pipe IPC (`\\.\pipe\CopyTej`, 1 MiB cap, `ERROR_PIPE_BUSY` retry).

---

## Benchmarks (`D:\` → `E:\`, Same SSD, `--release`)

Measured on Windows with `rustc 1.100.1` (warm page cache; CopyTej uses atomic `.copytej.part` staging + `MoveFileExW`).

### Large File — `512 MB` Single File

| Tool | Time | Throughput |
| :--- | :---: | :---: |
| **CopyTej** (atomic, no verify) | **0.252s** | **2,029.6 MB/s** |
| Robocopy (default) | 0.300s | 1,706.2 MB/s |
| Windows `cmd copy` | 0.311s | 1,647.5 MB/s |
| CopyTej (atomic + inline `BLAKE3` verify) | 0.654s | 782.9 MB/s |

### Small Files — `1,000 × 16 KB` (`16 MB` Total)

| Tool | Time | Throughput | Files/s |
| :--- | :---: | :---: | :---: |
| Robocopy (`/MT:8`) | **0.317s** | **49.4 MB/s** | **3,159** |
| **CopyTej** (fast-path parallel ×8, atomic) | 0.756s | 20.7 MB/s | 1,324 |
| Windows `xcopy` | 2.105s | 7.4 MB/s | 475 |
| CopyTej (previous sequential baseline) | 7.154s | 2.2 MB/s | 140 |

*The fast-path engine cut 512 MB copy time from `0.760s` → **`0.252s`** (3.0× faster) and small-file batch time from `7.154s` → **`0.756s`** (9.5× faster).*

---

## Workspace Structure

```text
CopyTej/
├── app/                   # Pure Rust GPUI desktop application (copytej-app)
│   └── src/
│       ├── engine/        # TransferEngine, QueueManager, ConflictManager, hasher
│       ├── ipc/           # Bounded Named Pipe server (\\.\pipe\CopyTej)
│       ├── store/         # SQLite WAL persistence & summaries
│       ├── ui/            # Modular GPUI Kit views (mod, transfers, conflict_dialog, new_transfer, history, settings)
│       ├── commands.rs    # OS dialogs (rfd), context menu registry, CSV/JSON export
│       ├── interceptor.rs # Ctrl+Shift+V hotkey, Win11 tab resolution, opt-in Ctrl+V hook
│       └── lib.rs         # Process-lifetime Tokio runtime & GPUI bootstrap
├── shell-ext/             # Shell extension crate (copytej-shell)
├── docs/                  # GitHub Pages site (index.html, style.css) & wiki.md
├── CHANGELOG.md
└── register_context_menu.ps1
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+1` – `Ctrl+4` | Switch tabs (`Active transfers`, `New transfer`, `History`, `Settings`) |
| `Ctrl+N` | Open **New transfer** |
| `Up` / `Down` / `Home` / `End` | Move selection in **Active transfers** or **History** |
| `Space` | Pause or resume selected active job |
| `Delete` | Cancel selected active job or delete selected history job |
| `Esc` | Dismiss banner or close modal dialog |

---

## Getting Started

### Prerequisites

* **Rust Toolchain:** Installed via [rustup](https://rustup.rs/) (edition 2024, MSVC target on Windows).
* **cargo-nextest** *(optional)*: `cargo install cargo-nextest`.
* **cargo-dist** *(optional, for local MSI packaging)*: `cargo install cargo-dist`.

### Build & Run

```powershell
# Clone the repository
git clone https://github.com/SV-stark/CopyTej.git
cd CopyTej

# Run in development
cargo run -p copytej-app

# Lint and run tests
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace   # or: cargo test --workspace

# Build optimized release binary
cargo build --release -p copytej-app
```

> The compiled executable is located at `target/release/copytej-app.exe`.

### Releases (Velopack)

Tagged releases (`v*`) are automatically built and published via [`.github/workflows/velopack.yml`](.github/workflows/velopack.yml) producing:
- `CopyTej-win-Setup.exe` (fast, per-user installer — no Admin required)
- `CopyTej-win-Portable.zip`
- Delta `.nupkg` packages & feed metadata for built-in auto-updates

### Documentation

* **GitHub Pages:** [sv-stark.github.io/CopyTej](https://sv-stark.github.io/CopyTej/)
* **Wiki / Technical Guide:** [docs/wiki.md](docs/wiki.md)
* **Changelog:** [CHANGELOG.md](CHANGELOG.md)
