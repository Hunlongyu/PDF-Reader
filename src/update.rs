//! NSH verifies the feed and payload. Portable builds exchange only their
//! own files, after the reader has closed or on an explicit restart.
mod http;
mod package;
#[cfg(test)]
mod tests;

use crate::{shell::APP_ID, web_url::WebUrl};
use nsh_core::{element::desktop, prelude::*, storage::Storage};
use nsh_updater::{Available, Config, Manifest};
use package::{Installation, Pending};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Only build-time configuration can authorize a feed. Never trust a PDF,
// a command-line URL or a replacement JSON file next to a portable copy.
const CONFIG: Option<&str> = option_env!("LEAF_UPDATE_CONFIG");
const PAGE: Option<&str> = option_env!("LEAF_DOWNLOAD_PAGE");
const MANIFEST_NAME: &str = if cfg!(target_arch = "aarch64") {
    if cfg!(feature = "pro") {
        "latest-pro-arm64.json"
    } else {
        "latest-arm64.json"
    }
} else if cfg!(feature = "pro") {
    "latest-pro.json"
} else {
    "latest.json"
};
// A developer build may query and verify the official feed on demand. It
// must never schedule an update or replace the executable being debugged.
const DEBUG_CHECK: bool =
    cfg!(all(debug_assertions, target_arch = "x86_64")) && CONFIG.is_none() && PAGE.is_none();
const CAN_CHECK: bool =
    cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) && (CONFIG.is_some() || DEBUG_CHECK);
const CAN_INSTALL: bool = CAN_CHECK && !cfg!(debug_assertions) && CONFIG.is_some();
const RELEASES: &str = "https://github.com/Hunlongyu/PDF-Reader/releases/latest";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const ENABLED: &str = "reader.auto_update";
const LAST_CHECK: &str = "reader.update_last_check";
const DAY: u64 = 86_400;

// Portable and installed copies can share AppData preferences. Checking one
// must not suppress the check for a different executable for the whole day.
fn check_key() -> String {
    std::env::current_exe().map_or_else(
        |_| LAST_CHECK.to_owned(),
        |path| {
            format!(
                "{LAST_CHECK}.{}",
                nsh_updater::sha256(path.as_os_str().as_encoded_bytes())
            )
        },
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Unconfigured,
    Idle,
    Checking,
    NoManifest,
    Current,
    Available(String),
    Downloading,
    Ready(String),
    Manual,
    Network,
    Invalid,
    Failed,
}

impl Status {
    pub fn failed(&self) -> bool {
        matches!(
            self,
            Self::Failed | Self::Network | Self::Invalid | Self::NoManifest
        )
    }
}

// WinHTTP is synchronous. A cancelled request may still be waiting for its
// next read, so give every job its own token and ignore late completions.
#[derive(Default)]
struct Transfer {
    cancelled: AtomicBool,
    bytes: AtomicU64,
    patch_size: AtomicU64,
    #[cfg(feature = "pro")]
    proxy: crate::proxy::Proxy,
}

impl Transfer {
    fn start() -> Arc<Self> {
        // Snapshot preferences on the UI thread before the worker starts.
        Arc::new(Self {
            #[cfg(feature = "pro")]
            proxy: crate::proxy::Proxy::saved(),
            ..Self::default()
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn active(&self) -> bool {
        !self.cancelled.load(Ordering::Relaxed)
    }

    fn received(&self, bytes: u64) -> Result<(), ()> {
        if !self.active() {
            return Err(());
        }
        self.bytes.store(bytes, Ordering::Relaxed);
        Ok(())
    }

    fn progress(&self, size: Option<u64>) -> String {
        let patch = self.patch_size.load(Ordering::Relaxed);
        let size = if patch > 0 { Some(patch) } else { size };
        let received = self.bytes.load(Ordering::Relaxed);
        match size {
            Some(size) if size > 0 => format!("{}%", received.saturating_mul(100) / size),
            _ => format!("{:.1} MiB", received as f64 / 1_048_576.),
        }
    }
}

fn page() -> Option<&'static str> {
    PAGE.or(DEBUG_CHECK.then_some(RELEASES))
        .filter(|url| url.starts_with("https://") && WebUrl::parse(url).is_some())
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

fn fetch(url: &str, limit: u64, job: &Transfer) -> Result<Vec<u8>, Status> {
    if !job.active() {
        return Err(Status::Idle);
    }
    let mut bytes = Vec::new();
    http::get(job, url, limit, |part| {
        if !job.active() {
            return Err(());
        }
        bytes.extend_from_slice(part);
        Ok(())
    })
    .map_err(|error| match error {
        http::Error::NotFound => Status::NoManifest,
        http::Error::Network => Status::Network,
    })?;
    Ok(bytes)
}

fn matches_channel(config: &Config) -> bool {
    let url = config.manifest_url();
    config.id == APP_ID
        && url.starts_with("https://")
        && url
            .rsplit_once('/')
            .is_some_and(|(_, name)| name == MANIFEST_NAME)
        && (!cfg!(any(feature = "pro", target_arch = "aarch64")) || config.public_key.is_some())
}

fn signature_url(config: &Config) -> Option<String> {
    // The detached signature follows the edition and architecture of the feed.
    config.public_key.as_ref()?;
    Some(format!("{}.sig", config.manifest_url()))
}

fn feed() -> Result<Config, Status> {
    let config = if DEBUG_CHECK {
        let raw = serde_json::json!({
            "id": APP_ID,
            "version": VERSION,
            "url": format!("{RELEASES}/download/{MANIFEST_NAME}"),
            "publicKey": include_str!("../assets/windows-update.pub").trim()
        });
        Config::parse(raw.to_string().as_bytes())
    } else {
        Config::parse(CONFIG.ok_or(Status::Unconfigured)?.as_bytes())
    }
    .map_err(|_| Status::Failed)?;
    if !matches_channel(&config) || config.version != VERSION {
        return Err(Status::Failed);
    }
    Ok(config)
}

fn offer(
    config: &Config,
    manifest: &[u8],
    signature: Option<&[u8]>,
) -> Result<Option<Available>, Status> {
    if !matches_channel(config) {
        return Err(Status::Invalid);
    }
    let mut update = config
        .check(manifest, signature, &nsh_updater::platform())
        .map_err(|_| Status::Invalid)?;
    // The reader keeps its original app ID even when the display name changes.
    let info: Manifest = serde_json::from_slice(manifest).map_err(|_| Status::Invalid)?;
    if info.id != APP_ID || !info.platforms.contains_key(&nsh_updater::platform()) {
        return Err(Status::Invalid);
    }
    if let Some(asset) = &mut update {
        if config.public_key.is_none() {
            asset.delta = None;
        }
        let Some(hash) = &asset.sha256 else {
            return Err(Status::Manual);
        };
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !asset.url.starts_with("https://")
            || asset.size == Some(0)
        {
            return Err(Status::Invalid);
        }
    }
    Ok(update)
}

fn check(job: &Transfer) -> Result<Option<Available>, Status> {
    let config = feed()?;
    if CAN_INSTALL {
        Installation::current(CONFIG.ok_or(Status::Unconfigured)?)?;
    }
    let manifest = fetch(&config.manifest_url(), 1024 * 1024, job)?;
    let signature = signature_url(&config)
        .map(|url| fetch(&url, 4096, job))
        .transpose()
        .map_err(|status| match status {
            Status::NoManifest => Status::Invalid,
            other => other,
        })?;
    offer(&config, &manifest, signature.as_deref())
}

#[derive(Clone, Copy)]
pub struct Updater {
    pub status: Signal<Status>,
    pub automatic: Signal<bool>,
    pub progress: Signal<String>,
    owner: Owner,
    running: Stored<Option<Arc<Transfer>>>,
    offer: Stored<Option<Available>>,
    staged: Stored<Option<Pending>>,
    auto_job: Stored<bool>,
    signed_portable: bool,
}

impl Updater {
    pub fn new() -> Self {
        let state = if CAN_CHECK {
            Status::Idle
        } else if page().is_some() {
            Status::Manual
        } else {
            Status::Unconfigured
        };
        let this = Self {
            status: signal(state),
            automatic: signal(Storage::get_item(ENABLED).as_deref() != Some("false")),
            progress: signal(String::new()),
            owner: Owner::current(),
            running: stored(None),
            offer: stored(None),
            staged: stored(None),
            auto_job: stored(false),
            signed_portable: CAN_INSTALL
                && feed()
                    .is_ok_and(|config| config.public_key.is_some() && Installation::is_portable()),
        };
        if CAN_INSTALL {
            // This owner outlives the About pane and the main window.
            desktop::on_app_quit(move || {
                if let Some(job) = this.running.replace(None) {
                    job.cancel();
                }
                // On Windows run_app terminates the process. Finish here,
                // before returning a future subject to NSH's quit timeout.
                this.finish_automatic();
                async {}
            });
            if !crate::perf::isolated() && !cfg!(feature = "bench-stages") {
                set_timeout(Duration::from_secs(8), move || this.scheduled_check());
            }
        }
        this
    }

    fn scheduled_check(self) {
        self.check_if_due();
        // A failed transfer can recover without waiting another full day.
        set_timeout(Duration::from_secs(3600), move || self.scheduled_check());
    }

    fn check_if_due(self) {
        let last = Storage::get_item(&check_key()).and_then(|s| s.parse().ok());
        if self.automatic.get_untracked()
            && due(last, now())
            && self
                .status
                .with_untracked(|s| matches!(s, Status::Idle | Status::Current) || s.failed())
        {
            self.check(true);
        }
    }

    pub fn set_automatic(self, enabled: bool) {
        self.automatic.set(enabled);
        let _ = Storage::set_item(ENABLED, enabled.to_string());
        if !enabled && self.auto_job.get() {
            // Let a paused automatic transfer restart on re-enable. An
            // explicit Cancel instead leaves the offer for manual download.
            self.offer.replace(None);
            self.cancel();
        } else if enabled && CAN_INSTALL {
            self.check_if_due();
        }
    }

    pub fn portable_automatic(self) -> bool {
        self.signed_portable
    }

    pub fn install_on_quit(self) -> bool {
        self.automatic.get()
            && self.auto_job.get()
            && self.signed_portable
            && self
                .staged
                .with(|staged| staged.as_ref().is_some_and(Pending::portable))
    }

    fn finish_automatic(self) {
        let install = self.install_on_quit();
        if let Some(pending) = self.staged.replace(None)
            && install
        {
            // Do not reopen the app. A failed swap rolls back and can be
            // retried at next launch, even after a short reading session.
            let _ = pending.finish();
        }
    }

    pub fn needs_attention(self) -> bool {
        self.status
            .with(|s| matches!(s, Status::Ready(_) | Status::Available(_)))
    }

    fn cancel(self) {
        if let Some(job) = self.running.replace(None) {
            job.cancel();
            self.status.set(self.offer.with(|offer| match offer {
                Some(asset) => Status::Available(asset.version.clone()),
                None => Status::Idle,
            }));
        }
    }

    pub fn has_download_page(self) -> bool {
        page().is_some()
    }

    pub fn can_check(self) -> bool {
        CAN_CHECK
    }

    pub fn can_install(self) -> bool {
        CAN_INSTALL
    }

    pub fn open_download_page(self) {
        if let Some(url) = page() {
            let previous = self.status.get_untracked();
            self.owner.run(|| {
                spawn(async move {
                    if !open_url(url).await && self.status.get_untracked() == previous {
                        self.status.set(Status::Failed);
                    }
                });
            });
        }
    }

    pub fn act(self) {
        match self.status.get_untracked() {
            Status::Idle
            | Status::Current
            | Status::NoManifest
            | Status::Network
            | Status::Invalid
            | Status::Failed
                if CAN_CHECK =>
            {
                self.check(false)
            }
            Status::Checking | Status::Downloading => {
                self.auto_job.replace(false);
                self.cancel();
            }
            Status::Available(_) if CAN_INSTALL => self.download(false),
            Status::Available(_) => self.open_download_page(),
            Status::Ready(_) => {
                if let Some(pending) = self.staged.replace(None) {
                    nsh_core::restart::remember_program();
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
        let job = Transfer::start();
        self.running.replace(Some(job.clone()));
        self.auto_job.replace(automatic);
        self.offer.replace(None);
        self.status.set(Status::Checking);
        self.owner.run(|| {
            spawn(async move {
                let worker = job.clone();
                let result = blocking(move || check(&worker))
                    .await
                    .unwrap_or(Err(Status::Failed));
                if !job.active() {
                    return;
                }
                self.running.replace(None);
                match result {
                    Ok(None) => {
                        if CAN_INSTALL {
                            let _ = Storage::set_item(check_key(), now().to_string());
                        }
                        self.status.set(Status::Current);
                    }
                    Ok(Some(asset)) if !CAN_INSTALL => {
                        self.status.set(Status::Available(asset.version));
                    }
                    Ok(Some(asset)) => {
                        // Do not wait a day to retry an interrupted download or
                        // a portable update which could not be applied at exit.
                        Storage::remove_item(&check_key());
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
        let Some(asset) = self.offer.get() else {
            return;
        };
        let job = Transfer::start();
        self.running.replace(Some(job.clone()));
        self.progress.set(job.progress(asset.size));
        self.status.set(Status::Downloading);
        self.auto_job.replace(automatic);
        self.owner.run(|| {
            self.track(job.clone(), asset.size);
            spawn(async move {
                let version = asset.version.clone();
                let worker = job.clone();
                let result = blocking(move || {
                    Installation::current(CONFIG.ok_or(Status::Unconfigured)?)?
                        .download(&asset, &worker)
                })
                .await
                .unwrap_or(Err(Status::Failed));
                if !job.active() {
                    return;
                }
                self.running.replace(None);
                self.offer.replace(None);
                match result {
                    Ok(pending) => {
                        self.staged.replace(Some(pending));
                        self.status.set(Status::Ready(version));
                    }
                    Err(status) => {
                        self.status.set(status);
                    }
                }
            });
        });
    }

    fn track(self, job: Arc<Transfer>, size: Option<u64>) {
        set_timeout(Duration::from_millis(200), move || {
            if self
                .running
                .with(|current| current.as_ref().is_some_and(|v| Arc::ptr_eq(v, &job)))
            {
                self.progress.set(job.progress(size));
                self.track(job, size);
            }
        });
    }
}
