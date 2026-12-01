<div align="center">

# CopyTej — High-Performance File Transfer Utility

<p align="center">
  <img src="public/logo.png" alt="CopyTej Logo" width="160" />
</p>

**A blazing-fast, single-instance Windows file transfer utility built in Pure Rust with GPUI (`gpui-kit 0.12.0` + `gpui-fast 0.1.20` DirectX 12).**  
*Modern hardware-accelerated alternative to TeraCopy and UltraCopier, engineered for maximum local and network transfer throughput, atomic crash-safe writes, and native Windows Explorer integration.*

---

[![Build & Test](https://github.com/SV-stark/CopyTej/actions/workflows/build.yml/badge.svg)](https://github.com/SV-stark/CopyTej/actions/workflows/build.yml)
[![Latest Release (MSI)](https://img.shields.io/github/v/release/SV-stark/CopyTej?label=Download%20MSI&logo=windows&style=flat-square)](https://github.com/SV-stark/CopyTej/releases/latest)
[![Webpage](https://img.shields.io/badge/Webpage-CopyTej%20Site-blue?logo=githubpages&style=flat-square)](https://sv-stark.github.io/CopyTej/)

</div>

---

## 🚀 Key Features

* **⚡ Pure Rust DirectX 12 UI (`gpui-kit` + `gpui-fast`):** Zero WebView2, Chromium, or Node.js overhead—hardware-accelerated native rendering with event-driven updates and non-blocking OS file dialogs (`rfd`).
* **🖱️ Windows Explorer Interceptor (`Ctrl+Shift+V`):** Copy or cut files normally in Explorer (`Ctrl+C` / `Ctrl+X`), then press `Ctrl+Shift+V` to resolve the active Explorer/Desktop directory via COM (`IShellWindows` / `IWebBrowser2`) and start transferring immediately.
* **🛡️ Atomic Staging (`.copytej.part`) & `MoveFileExW`:** Transfers stage into `.copytej.part` and atomically rename into place (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`) after verification, with safe resume and automatic `.copytej.part` cleanup on cancel.
* **⚡ NTFS/ReFS Block Cloning & Same-Volume Move Optimization:** Supports `FSCTL_DUPLICATE_EXTENTS_TO_FILE` reflinks on ReFS and instant same-volume `Move` renames after conflict resolution.
* **🚀 Double-Buffered Chunked Pipeline:** Adaptive `64 KB – 4 MB` buffer pooling over Tokio channels with automatic retry/resume (up to 3 attempts) and source size-change validation.
* **🎛️ Debt-Based Global Rate Limiter:** Token-bucket bandwidth throttling across all active transfers (including low speed limits under `8 MB/s`).
* **🔐 Streaming Checksum Verification:** Safe buffered streaming verification supporting **BLAKE3** (Rayon-accelerated), **XXHash3**, **CRC32**, **MD5**, and **SHA-256**.
* **🔌 Single-Instance Named Pipe IPC (`\\.\pipe\CopyTej`):** Bounded (`1 MiB`) Named Pipe server with `ERROR_PIPE_BUSY` retry so multi-file Explorer launches forward cleanly into the active instance.
* **📂 Native HKCU Explorer Context Menu:** Registers both *"Copy with CopyTej"* and *"Move with CopyTej"* for files and directories without requiring Administrator privileges.
* **📊 SQLite WAL Persistence & CSV/JSON Export:** Transactional SQLite (`WAL` + `busy_timeout`) job history with single-query summaries and per-job CSV/JSON report export.

---

## 🛠️ Architecture Overview

```text
                          ┌──────────────────────────┐
                          │  Windows File Explorer   │
                          └─────────────┬────────────┘
                    (Context Menu / CLI)│(Ctrl+Shift+V COM Interceptor)
                                        ▼
                          ┌──────────────────────────┐
                          │   CopyTej CLI / Pipe     │
                          │  (\\.\pipe\CopyTej IPC)  │
                          └─────────────┬────────────┘
                                        │
                  ┌─────────────────────┴─────────────────────┐
                  ▼                                           ▼
     ┌────────────────────────┐                  ┌────────────────────────┐
     │   GPUI Kit Desktop UI  │◄── broadcast ────┤  Tokio Runtime +       │
     │  (gpui-fast DX12, rfd) │    events        │  QueueManager / Engine │
     └────────────┬───────────┘                  └────────────┬───────────┘
                  │                                           │
                  └───────────────────┬───────────────────────┘
                                      ▼
                         ┌────────────────────────┐
                         │  SQLite WAL Store      │
                         │  (Jobs, Files, Config) │
                         └────────────────────────┘
```

---

## 💻 Getting Started

### 📋 Prerequisites

* **Rust Toolchain:** Installed via [rustup](https://rustup.rs/) (edition 2024, MSVC target on Windows).
* **cargo-dist** *(optional, for local MSI packaging)*: `cargo install cargo-dist`.

### 🔧 Build & Run

```powershell
# Clone the repository
git clone https://github.com/SV-stark/CopyTej.git
cd CopyTej

# Run in development
cargo run -p copytej-app

# Run tests and lints
cargo clippy --workspace --all-targets
cargo test --workspace

# Build optimized release binary
cargo build --release -p copytej-app
```

> The compiled executable is located at `target/release/copytej-app.exe`.

### 📦 Windows MSI Releases

Tagged releases (`v*`) are automatically built and published as Windows `.msi` installers via `cargo-dist` (`.github/workflows/release.yml`).
