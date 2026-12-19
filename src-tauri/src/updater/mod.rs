//! Modpack updater (phase 1).
//!
//! Contract shared with the v1 launcher and the publishing tools (`build_pack_release.py`):
//! - `https://cdn.playplomo.com/manifest.json`       release channel, files under `files/`
//! - `https://cdn.playplomo.com/manifest-alpha.json` alpha channel,   files under `files-alpha/`
//!
//! Planned pieces: `manifest` (ETag cache per channel, schema 1 validation, plan against
//! `.plomo/installed-manifest.json`), `downloader` (16 parallel HTTP/1.1 downloads, SHA-256,
//! atomic writes, retries) and `verify` (full SHA-256 check of every managed file).
