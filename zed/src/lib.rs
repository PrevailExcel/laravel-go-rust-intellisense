//! Zed extension: starts `laravel-go-rust-ls` for Go, Rust and HTML files.
//! Uses the binary on PATH when present, otherwise downloads the matching
//! release from GitHub.

use std::fs;

use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

const REPO: &str = "PrevailExcel/laravel-go-rust-intellisense";
const BIN: &str = "laravel-go-rust-ls";

struct LaravelGoRust {
    cached: Option<String>,
}

impl LaravelGoRust {
    fn binary(&mut self, id: &LanguageServerId, worktree: &zed::Worktree) -> Result<String> {
        if let Some(path) = LspSettings::for_worktree("laravel-go-rust", worktree)
            .ok()
            .and_then(|s| s.binary)
            .and_then(|b| b.path)
        {
            return Ok(path);
        }
        if let Some(path) = worktree.which(BIN) {
            return Ok(path);
        }
        if let Some(path) = &self.cached {
            if fs::metadata(path).is_ok_and(|m| m.is_file()) {
                return Ok(path.clone());
            }
        }

        zed::set_language_server_installation_status(id, &zed::LanguageServerInstallationStatus::CheckingForUpdate);
        let release = zed::latest_github_release(REPO, zed::GithubReleaseOptions { require_assets: true, pre_release: false })?;
        let (os, arch) = zed::current_platform();
        let target = match (os, arch) {
            (zed::Os::Mac, zed::Architecture::Aarch64) => "aarch64-apple-darwin",
            (zed::Os::Mac, _) => "x86_64-apple-darwin",
            (zed::Os::Linux, zed::Architecture::Aarch64) => "aarch64-unknown-linux-gnu",
            (zed::Os::Linux, _) => "x86_64-unknown-linux-gnu",
            (zed::Os::Windows, _) => "x86_64-pc-windows-msvc",
        };
        let (ext, kind) = match os {
            zed::Os::Windows => ("zip", zed::DownloadedFileType::Zip),
            _ => ("tar.gz", zed::DownloadedFileType::GzipTar),
        };
        let asset_name = format!("{BIN}-{target}.{ext}");
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == asset_name)
            .ok_or_else(|| format!("no release asset named {asset_name}"))?;

        let dir = format!("{BIN}-{}", release.version);
        let exe = if os == zed::Os::Windows { format!("{BIN}.exe") } else { BIN.to_string() };
        let path = format!("{dir}/{exe}");
        if !fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            zed::set_language_server_installation_status(id, &zed::LanguageServerInstallationStatus::Downloading);
            zed::download_file(&asset.download_url, &dir, kind).map_err(|e| format!("download failed: {e}"))?;
            zed::make_file_executable(&path)?;
            // Remove older versions.
            if let Ok(entries) = fs::read_dir(".") {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with(BIN) && name != dir {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
        self.cached = Some(path.clone());
        Ok(path)
    }
}

impl zed::Extension for LaravelGoRust {
    fn new() -> Self {
        Self { cached: None }
    }

    fn language_server_command(&mut self, id: &LanguageServerId, worktree: &zed::Worktree) -> Result<zed::Command> {
        Ok(zed::Command { command: self.binary(id, worktree)?, args: vec!["--stdio".into()], env: Default::default() })
    }

    fn language_server_initialization_options(
        &mut self,
        _id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<Option<zed::serde_json::Value>> {
        Ok(LspSettings::for_worktree("laravel-go-rust", worktree).ok().and_then(|s| s.initialization_options))
    }
}

zed::register_extension!(LaravelGoRust);
