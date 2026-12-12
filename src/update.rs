//! The NSH Rust updater owns version checks, signatures, download integrity,
//! staging and replacement. The reader provides HTTPS and a bilingual UI.
mod http;
mod package;
#[cfg(test)]
mod tests;

use crate::{shell::APP_ID, web_url::WebUrl};
use nsh_core::{element::desktop, prelude::*, storage::Storage};
use nsh_updater::{Available, Config, Manifest};
use package::{Installation, Pending};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Only build-time configuration can authorize a feed. Never trust a PDF,
// a command-line URL or a replacement JSON file next to a portable copy.
const CONFIG: Option<&str> = option_env!("LEAF_UPDATE_CONFIG");
const PAGE: Option<&str> = option_env!("LEAF_DOWNLOAD_PAGE");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const ENABLED: &str = "reader.auto_update";
const LAST_CHECK: &str = "reader.update_last_check";
const DAY: u64 = 86_400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Unconfigured,
    Idle,
    Checking,
    Current,
    Available(String),
    Downloading,
    Ready(String),
    Manual,
    Failed,
}

fn page() -> Option<&'static str> {
    PAGE.filter(|url| url.starts_with("https://") && WebUrl::parse(url).is_some())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn due(last: Option<u64>, time: u64) -> bool {
    last.is_none_or(|last| last > time || time - last >= DAY)
}

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, Status> {
    let mut bytes = Vec::new();
    http::get(url, limit, |part| {
        bytes.extend_from_slice(part);
        Ok(())
    })
    .map_err(|_| Status::Failed)?;
    Ok(bytes)
}

fn offer(
    config: &Config,
    manifest: &[u8],
    signature: Option<&[u8]>,
) -> Result<Option<Available>, Status> {
    let update = config
        .check(manifest, signature, &nsh_updater::platform())
        .map_err(|_| Status::Failed)?;
    // NSH also supports migrating to a different app ID. Glyphly never does.
    let info: Manifest = serde_json::from_slice(manifest).map_err(|_| Status::Failed)?;
    if info.id != APP_ID || !info.platforms.contains_key(&nsh_updater::platform()) {
        return Err(Status::Failed);
    }
    if let Some(asset) = &update {
        let Some(hash) = &asset.sha256 else {
            return Err(Status::Manual);
        };
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !asset.url.starts_with("https://")
        {
            return Err(Status::Failed);
        }
    }
    Ok(update)
}

fn check() -> Result<Option<Available>, Status> {
    let raw = CONFIG.ok_or(Status::Unconfigured)?;
    let config = Config::parse(raw.as_bytes()).map_err(|_| Status::Failed)?;
    if config.id != APP_ID || config.version != VERSION {
        return Err(Status::Failed);
    }
    Installation::current(raw)?;
    let manifest = fetch(&config.manifest_url(), 1024 * 1024)?;
    let signature = config
        .signature_url()
        .map(|url| fetch(&url, 4096))
        .transpose()?;
    offer(&config, &manifest, signature.as_deref())
}

#[derive(Clone, Copy)]
pub struct Updater {
    pub status: Signal<Status>,
    pub automatic: Signal<bool>,
    owner: Owner,
    offer: Stored<Option<Available>>,
    staged: Stored<Option<Pending>>,
    auto_job: Stored<bool>,
}

impl Updater {
    pub fn new() -> Self {
        let state = if CONFIG.is_some() {
            Status::Idle
        } else if page().is_some() {
            Status::Manual
        } else {
            Status::Unconfigured
        };
        let this = Self {
            status: signal(state),
            automatic: signal(Storage::get_item(ENABLED).as_deref() != Some("false")),
            owner: Owner::current(),
            offer: stored(None),
            staged: stored(None),
            auto_job: stored(false),
        };
        if CONFIG.is_some() {
            // This owner outlives the About pane and the main window.
            desktop::on_app_quit(move || {
                if let Some(pending) = this.staged.replace(None)
                    && pending.finish().is_err()
                {
                    Storage::remove_item(LAST_CHECK);
                }
                async {}
            });
            if !crate::perf::isolated() && !cfg!(feature = "bench-stages") {
                set_timeout(Duration::from_secs(8), move || this.scheduled_check());
            }
        }
        this
    }

    fn scheduled_check(self) {
        let last = Storage::get_item(LAST_CHECK).and_then(|s| s.parse().ok());
        if self.automatic.get_untracked()
            && due(last, now())
            && matches!(
                self.status.get_untracked(),
                Status::Idle | Status::Current | Status::Failed
            )
        {
            self.check(true);
        }
        set_timeout(Duration::from_secs(DAY), move || self.scheduled_check());
    }

    pub fn set_automatic(self, enabled: bool) {
        self.automatic.set(enabled);
        let _ = Storage::set_item(ENABLED, enabled.to_string());
        if !enabled && self.auto_job.get() && self.staged.replace(None).is_some() {
            self.status.set(Status::Idle);
            Storage::remove_item(LAST_CHECK);
        }
    }

    pub fn has_download_page(self) -> bool {
        page().is_some()
    }

    pub fn open_download_page(self) {
        if let Some(url) = page() {
            self.owner.run(|| {
                spawn(async move {
                    if !open_url(url).await {
                        self.status.set(Status::Failed);
                    }
                });
            });
        }
    }

    pub fn act(self) {
        match self.status.get_untracked() {
            Status::Idle | Status::Current | Status::Failed if CONFIG.is_some() => {
                self.check(false)
            }
            Status::Available(_) => self.download(false),
            Status::Ready(_) => {
                if let Some(pending) = self.staged.replace(None) {
                    match pending.finish() {
                        Ok(()) => desktop::restart(),
                        Err(status) => self.status.set(status),
                    }
                }
            }
            Status::Manual | Status::Failed => self.open_download_page(),
            _ => {}
        }
    }

    fn check(self, automatic: bool) {
        self.status.set(Status::Checking);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(check).await.unwrap_or(Err(Status::Failed));
                if result.is_ok() {
                    let _ = Storage::set_item(LAST_CHECK, now().to_string());
                }
                match result {
                    Ok(None) => self.status.set(Status::Current),
                    Ok(Some(asset)) => {
                        let version = asset.version.clone();
                        self.offer.replace(Some(asset));
                        if automatic && self.automatic.get_untracked() {
                            self.download(true);
                        } else {
                            self.status.set(Status::Available(version));
                        }
                    }
                    Err(status) => self.status.set(status),
                }
            });
        });
    }

    fn download(self, automatic: bool) {
        let Some(asset) = self.offer.replace(None) else {
            return;
        };
        self.status.set(Status::Downloading);
        self.auto_job.replace(automatic);
        self.owner.run(|| {
            spawn(async move {
                let version = asset.version.clone();
                let result = blocking(move || {
                    Installation::current(CONFIG.ok_or(Status::Unconfigured)?)?.download(&asset)
                })
                .await
                .unwrap_or(Err(Status::Failed));
                match result {
                    Ok(pending) if !automatic || self.automatic.get_untracked() => {
                        self.staged.replace(Some(pending));
                        self.status.set(Status::Ready(version));
                    }
                    Ok(_) => self.status.set(Status::Idle),
                    Err(status) => self.status.set(status),
                }
            });
        });
    }
}
