//! Pinned PP-OCRv6 models, downloaded one tier at a time. See assets/ocr/README.md.
use super::Tier;
use crate::proxy::Proxy;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use url::Url;

const MISSING: &str = "pro.ocr.missing";
const INVALID: &str = "pro.ocr.invalid";
const FAILED: &str = "pro.ocr.download_failed";
const CANCELLED: &str = "pro.ocr.cancelled";

struct Asset {
    name: &'static str,
    url: &'static str,
    size: usize,
    sha256: &'static str,
}

const TINY: [Asset; 3] = [
    Asset {
        name: "det.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_det_onnx/resolve/2ba1506c0380b8f0b03dd142459aac66d4421f6c/inference.onnx",
        size: 1_780_590,
        sha256: "193bab7a04fca699a6c82e6abb5b81bdb28177f0abd4062552b04908dafb19f8",
    },
    Asset {
        name: "rec.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_rec_onnx/resolve/2612ab37152ae0a677521bae4e1e3d4fb4cf7c30/inference.onnx",
        size: 4_462_639,
        sha256: "9ef676d6ed3c88256a2d92c640c44f25b0c40947e111b14b8be8f594091563e6",
    },
    Asset {
        name: "dict.txt",
        url: "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/v3.7.0/ppocr/utils/dict/ppocrv6_tiny_dict.txt",
        size: 27_156,
        sha256: "c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd",
    },
];

// Small and Medium have identical recognition vocabularies, distinct from Tiny.
const DICT: Asset = Asset {
    name: "dict.txt",
    url: "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/v3.7.0/ppocr/utils/dict/ppocrv6_dict.txt",
    size: 74_947,
    sha256: "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d",
};

const SMALL: [Asset; 3] = [
    Asset {
        name: "det.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx",
        size: 9_880_512,
        sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    },
    Asset {
        name: "rec.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
        size: 21_159_378,
        sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
    },
    DICT,
];

const MEDIUM: [Asset; 3] = [
    Asset {
        name: "det.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_det_onnx/resolve/61323801669c338b7891481ec7bac61ce31b576a/inference.onnx",
        size: 62_032_837,
        sha256: "eb13b44b25bb36f89528b68720af8a61d9cf381176107f465db1757b65d086e1",
    },
    Asset {
        name: "rec.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx/resolve/50c7eacafc52fa7bcf4194e8cd08e46f8558504b/inference.onnx",
        size: 76_554_979,
        sha256: "9c09abf0957f7968c7586464b7397b84ad2387a0497a351af40e9acc71b673ba",
    },
    DICT,
];

fn files(tier: Tier) -> &'static [Asset; 3] {
    match tier {
        Tier::Tiny => &TINY,
        Tier::Small => &SMALL,
        Tier::Medium => &MEDIUM,
    }
}

pub(super) fn fingerprints(tier: Tier) -> [&'static str; 3] {
    files(tier).each_ref().map(|asset| asset.sha256)
}

pub(crate) fn size_mb(tier: Tier) -> String {
    let bytes: usize = files(tier).iter().map(|file| file.size).sum();
    format!("{:.2} MB", bytes as f64 / 1_000_000.)
}

impl Asset {
    fn check_file(&self, dir: &Path) -> Result<(), &'static str> {
        let meta = fs::symlink_metadata(dir.join(self.name)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => MISSING,
            _ => INVALID,
        })?;
        if !meta.is_file() || meta.len() != self.size as u64 {
            return Err(INVALID);
        }
        Ok(())
    }

    fn verify(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() != self.size {
            return Err(INVALID);
        }
        let mut hash = String::with_capacity(64);
        for byte in Sha256::digest(bytes) {
            write!(&mut hash, "{byte:02x}").unwrap();
        }
        if hash != self.sha256 {
            return Err(INVALID);
        }
        Ok(())
    }

    fn read(&self, dir: &Path) -> Result<Vec<u8>, &'static str> {
        self.check_file(dir)?;
        let mut bytes = Vec::with_capacity(self.size + 1);
        fs::File::open(dir.join(self.name))
            .and_then(|file| file.take(self.size as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| INVALID)?;
        self.verify(&bytes)?;
        Ok(bytes)
    }
}

/// Cheap UI hint. Always hash the actual bytes before passing them to the engine.
pub(crate) fn installed(dir: &Path, tier: Tier) -> bool {
    files(tier).iter().all(|file| file.check_file(dir).is_ok())
}

pub(crate) fn load(dir: &Path, tier: Tier) -> Result<qppocr::ModelSource, &'static str> {
    let [det, rec, dict] = files(tier);
    Ok(qppocr::ModelSource::Bytes {
        det: det.read(dir)?,
        rec: rec.read(dir)?,
        dict: Some(String::from_utf8(dict.read(dir)?).map_err(|_| INVALID)?),
        cls: None,
    })
}

fn check(cancel: &AtomicBool) -> Result<(), &'static str> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    Ok(())
}

pub(crate) fn download(
    dir: &Path,
    tier: Tier,
    proxy: &Proxy,
    cancel: &AtomicBool,
    progress: impl Fn(u8),
) -> Result<(), &'static str> {
    check(cancel)?;
    let tls = Arc::new(native_tls::TlsConnector::new().map_err(|_| FAILED)?);
    install(dir, files(tier), cancel, progress, |url| {
        let mut retry = true;
        fetch(url, cancel, |target| {
            // Proxy bypass rules are destination-specific. Re-evaluate them
            // after each redirect, especially when moving to a signed CDN URL.
            let builder = ureq::builder()
                .tls_connector(tls.clone())
                .https_only(true)
                .redirects(0)
                .try_proxy_from_env(false)
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(25))
                .timeout_write(Duration::from_secs(15));
            let agent = proxy.configure(builder, target)?.build();
            let request = agent.get(target).set("Accept-Encoding", "identity");
            match request.clone().call() {
                Err(ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _)) if retry => {
                    check(cancel)?;
                    retry = false;
                    request.call()
                }
                result => result,
            }
            .map_err(|_| FAILED)
        })
    })
}

fn trusted(target: &Url) -> bool {
    target.scheme() == "https"
        && target.port().is_none()
        && target.username().is_empty()
        && target.password().is_none()
        && target.domain().is_some_and(|host| {
            matches!(host, "huggingface.co" | "raw.githubusercontent.com")
                || host.ends_with(".huggingface.co")
                || host.ends_with(".hf.co")
        })
}

fn fetch(
    url: &str,
    cancel: &AtomicBool,
    mut request: impl FnMut(&str) -> Result<ureq::Response, &'static str>,
) -> Result<ureq::Response, &'static str> {
    let mut target = Url::parse(url).map_err(|_| FAILED)?;
    for _ in 0..=5 {
        check(cancel)?;
        if !trusted(&target) {
            return Err(FAILED);
        }
        let response = request(target.as_str())?;
        match response.status() {
            200 => return Ok(response),
            301 | 302 | 303 | 307 | 308 => {
                target = target
                    .join(response.header("Location").ok_or(FAILED)?)
                    .map_err(|_| FAILED)?;
            }
            _ => return Err(FAILED),
        }
    }
    Err(FAILED)
}

fn install(
    dir: &Path,
    files: &[Asset],
    cancel: &AtomicBool,
    progress: impl Fn(u8),
    fetch: impl Fn(&str) -> Result<ureq::Response, &'static str>,
) -> Result<(), &'static str> {
    let total: usize = files.iter().map(|file| file.size).sum();
    let mut done = 0;
    let mut last = 0;
    progress(0);
    // Count verified files on retry, even while waiting for the next response.
    // Only report 100% after every file has been verified and saved.
    let mut report = |bytes: usize| {
        let percent = (bytes as u64 * 100 / total as u64).min(99) as u8;
        if percent > last {
            progress(percent);
            last = percent;
        }
    };
    check(cancel)?;
    fs::create_dir_all(dir).map_err(|_| FAILED)?;
    for file in files {
        check(cancel)?;
        // A retry reuses verified files, including parts of a cancelled download.
        if file.read(dir).is_ok() {
            done += file.size;
            report(done);
            continue;
        }
        check(cancel)?;
        let response = fetch(file.url);
        check(cancel)?;
        let response = response?;
        if response.status() != 200 {
            return Err(FAILED);
        }
        if response
            .header("Content-Length")
            .is_some_and(|s| s.parse::<usize>() != Ok(file.size))
        {
            return Err(INVALID);
        }
        // The CDN may use a chunked body without Content-Length.
        let mut reader = response.into_reader().take(file.size as u64 + 1);
        let mut bytes = Vec::with_capacity(file.size);
        let mut buf = [0; 16 * 1024];
        loop {
            check(cancel)?;
            let n = reader.read(&mut buf);
            check(cancel)?;
            let n = n.map_err(|_| FAILED)?;
            if n == 0 {
                break;
            }
            if bytes.len() + n > file.size {
                return Err(INVALID);
            }
            bytes.extend_from_slice(&buf[..n]);
            report(done + bytes.len());
        }
        file.verify(&bytes)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| FAILED)?;
        temp.write_all(&bytes).map_err(|_| FAILED)?;
        temp.as_file().sync_all().map_err(|_| FAILED)?;
        check(cancel)?;
        temp.persist(dir.join(file.name)).map_err(|_| FAILED)?;
        done += file.size;
    }
    check(cancel)?;
    progress(100);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const SAMPLE: Asset = Asset {
        name: "sample",
        url: "https://example.org/sample",
        size: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };

    #[test]
    fn metadata_is_not_a_substitute_for_hashes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(!installed(dir, Tier::Tiny));
        assert_eq!(load(dir, Tier::Tiny).err(), Some(MISSING));
        for file in files(Tier::Tiny) {
            fs::File::create(dir.join(file.name))
                .unwrap()
                .set_len(file.size as u64)
                .unwrap();
        }
        assert!(installed(dir, Tier::Tiny));
        assert!(!installed(dir, Tier::Small));
        assert!(!installed(dir, Tier::Medium));
        assert_eq!(load(dir, Tier::Tiny).err(), Some(INVALID));
    }

    #[test]
    fn sizes_include_the_correct_dictionary_for_each_tier() {
        assert_eq!(size_mb(Tier::Tiny), "6.27 MB");
        assert_eq!(size_mb(Tier::Small), "31.11 MB");
        assert_eq!(size_mb(Tier::Medium), "138.66 MB");
        assert_ne!(TINY[2].sha256, SMALL[2].sha256);
        assert_eq!(SMALL[2].sha256, MEDIUM[2].sha256);
        for tier in [Tier::Tiny, Tier::Small, Tier::Medium] {
            for asset in files(tier) {
                assert!(trusted(&Url::parse(asset.url).unwrap()));
                assert_eq!(asset.sha256.len(), 64);
                assert!(asset.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
    }

    fn redirect(target: &str) -> ureq::Response {
        format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\n\r\n")
            .parse()
            .unwrap()
    }

    #[test]
    fn redirects_resolve_each_target_before_requesting_it() {
        let cancel = AtomicBool::new(false);
        let cdn = "https://us.aws.cdn.hf.co/blob?signature=test";
        let mut requested = Vec::new();
        let result = fetch(TINY[0].url, &cancel, |url| {
            requested.push(url.to_owned());
            Ok(match requested.len() {
                1 => redirect("/next"),
                2 => redirect(cdn),
                _ => ureq::Response::new(200, "OK", "abc").unwrap(),
            })
        });
        assert_eq!(result.unwrap().status(), 200);
        assert_eq!(requested, [TINY[0].url, "https://huggingface.co/next", cdn]);
    }

    #[test]
    fn redirects_cannot_leave_official_hosts_or_downgrade_transport() {
        let cancel = AtomicBool::new(false);
        for unsafe_target in [
            "http://huggingface.co/blob",
            "https://hf.co.example.org/",
            "https://otherhuggingface.co/",
            "https://user@huggingface.co/",
            "https://huggingface.co:8080/",
            "//127.0.0.1/",
        ] {
            let result = fetch(SMALL[1].url, &cancel, |url| {
                assert_eq!(url, SMALL[1].url);
                Ok(redirect(unsafe_target))
            });
            assert_eq!(result.err(), Some(FAILED));
        }
        let mut hops = 0;
        let result = fetch(MEDIUM[1].url, &cancel, |_| {
            hops += 1;
            Ok(redirect("/loop"))
        });
        assert_eq!(result.err(), Some(FAILED));
        assert_eq!(hops, 6);
    }

    #[test]
    fn rejects_bad_data_and_repairs_without_redownloading_valid_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join(SAMPLE.name);
        fs::write(&path, "bad").unwrap();
        let cancel = AtomicBool::new(false);
        let files = [
            Asset {
                name: "good",
                ..SAMPLE
            },
            SAMPLE,
        ];
        fs::write(dir.join("good"), "abc").unwrap();
        for body in ["ab", "abcd", "xyz"] {
            let result = install(
                dir,
                &files,
                &cancel,
                |_| {},
                |_| Ok(ureq::Response::new(200, "OK", body).unwrap()),
            );
            assert_eq!(result, Err(INVALID));
            assert_eq!(fs::read(&path).unwrap(), b"bad");
        }
        let count = Cell::new(0);
        let percent = Cell::new(0);
        install(
            dir,
            &files,
            &cancel,
            |n| percent.set(n),
            |_| {
                assert_eq!(percent.get(), 50);
                count.set(count.get() + 1);
                Ok(ureq::Response::new(200, "OK", "abc").unwrap())
            },
        )
        .unwrap();
        assert_eq!(count.get(), 1);
        assert_eq!(percent.get(), 100);
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        install(
            dir,
            &files,
            &cancel,
            |_| {},
            |_| panic!("already installed"),
        )
        .unwrap();
    }

    #[test]
    fn cancellation_does_not_publish_partial_bytes() {
        let root = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let result = install(
            root.path(),
            &[SAMPLE],
            &cancel,
            |p| {
                if p > 0 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            |_| Ok(ureq::Response::new(200, "OK", "abc").unwrap()),
        );
        assert_eq!(result, Err(CANCELLED));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    #[ignore = "downloads official PP-OCRv6 Tiny assets over HTTPS"]
    fn download_and_load_official_models() {
        let root = tempfile::tempdir().unwrap();
        let last = Cell::new(0);
        download(
            root.path(),
            Tier::Tiny,
            &Proxy::default(),
            &AtomicBool::new(false),
            |value| {
                assert!(value >= last.get() && value <= 100);
                last.set(value);
            },
        )
        .unwrap();
        assert_eq!(last.get(), 100);
        assert!(installed(root.path(), Tier::Tiny));
        crate::ocr::Engine::open(root.path(), Tier::Tiny).unwrap();
    }
}
