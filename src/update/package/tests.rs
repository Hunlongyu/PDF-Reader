use super::*;
use crate::update::MANIFEST_NAME;
use serde_json::json;
use std::io::Cursor;
use zip::{ZipWriter, write::SimpleFileOptions};

#[cfg(all(not(feature = "pro"), not(target_arch = "aarch64")))]
const OLD: &str = concat!(
    r#"{"id":"org.hunlongyu.leafreader","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","name":"PDF Reader","github":"test/reader"}"#
);
#[cfg(all(feature = "pro", not(target_arch = "aarch64")))]
const OLD: &str = concat!(
    r#"{"id":"org.hunlongyu.leafreader.pro","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","name":"PDF Reader Pro","url":"https://updates.invalid/latest-pro.json","#,
    r#""publicKey":"11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="}"#
);
#[cfg(target_arch = "aarch64")]
const OLD: &str = if cfg!(feature = "pro") {
    concat!(
        r#"{"id":"org.hunlongyu.leafreader.pro","version":""#,
        env!("CARGO_PKG_VERSION"),
        r#"","name":"PDF Reader Pro","url":"https://updates.invalid/latest-pro-arm64.json","publicKey":"11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="}"#
    )
} else {
    concat!(
        r#"{"id":"org.hunlongyu.leafreader","version":""#,
        env!("CARGO_PKG_VERSION"),
        r#"","name":"PDF Reader","url":"https://updates.invalid/latest-arm64.json","publicKey":"11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="}"#
    )
};
const NEW: &str = "9.0.1";
const LICENSE: &str = "licenses/BUILD_LICENSES/pdfium.txt";

fn metadata(version: &str) -> String {
    json!({"id":APP_ID, "version":version, "files":[EXE,DLL,APP,FEED,LICENSE]}).to_string()
}

fn archive(root: &str, exe: &str, app: &str, feed: &str) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (file, content) in [
        (exe, "new exe"),
        (DLL, "new dll"),
        (APP, app),
        (LICENSE, "license"),
        (FEED, feed),
    ] {
        zip.start_file(format!("{root}/{file}"), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn archive_requires_this_editions_root_executable_id_and_feed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update.zip");
    let accepts = |root, exe, app: &str, feed: &str| {
        fs::write(&path, archive(root, exe, app, feed)).unwrap();
        valid_archive(&path, NEW).is_some()
    };
    let (other_root, other_id, other_manifest) = if cfg!(feature = "pro") {
        ("PDF-Reader", "org.hunlongyu.leafreader", "latest.json")
    } else {
        (
            "PDF-Reader-Pro",
            "org.hunlongyu.leafreader.pro",
            "latest-pro.json",
        )
    };
    let app = metadata(NEW);
    let feed = OLD.replace(VERSION, NEW);
    assert!(accepts(ARCHIVE_ROOT, EXE, &app, &feed));
    assert!(!accepts(other_root, EXE, &app, &feed));
    assert!(!accepts(
        ARCHIVE_ROOT,
        OTHER_EXE,
        &app.replace(EXE, OTHER_EXE),
        &feed
    ));
    assert!(!accepts(
        ARCHIVE_ROOT,
        EXE,
        &app.replace(APP_ID, other_id),
        &feed
    ));
    assert!(!accepts(
        ARCHIVE_ROOT,
        EXE,
        &app,
        &feed.replace(APP_ID, other_id)
    ));
    assert!(!accepts(ARCHIVE_ROOT, EXE, &app, OLD));
    // Even a valid updater config with the right ID must not switch editions.
    let wrong_feed = json!({
        "id": APP_ID, "version": NEW,
        "url": format!("https://updates.invalid/{other_manifest}"),
        "publicKey": "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
    })
    .to_string();
    assert!(Config::parse(wrong_feed.as_bytes()).is_ok());
    assert!(!accepts(ARCHIVE_ROOT, EXE, &app, &wrong_feed));
}

fn mock_update() -> (Available, Vec<u8>) {
    let archive = archive(
        ARCHIVE_ROOT,
        EXE,
        &metadata(NEW),
        &OLD.replace(VERSION, NEW),
    );
    let mut asset = Available::default();
    asset.version = NEW.into();
    asset.size = Some(archive.len() as u64);
    asset.sha256 = Some(nsh_updater::sha256(&archive));
    (asset, archive)
}

#[test]
fn only_pro_installations_recognize_local_ocr_files_and_never_swap_them() {
    let (asset, archive) = mock_update();
    for installed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("reader");
        fs::create_dir_all(root.join("nsh/assets")).unwrap();
        fs::create_dir_all(root.join("licenses/BUILD_LICENSES")).unwrap();
        fs::write(root.join(APP), metadata(VERSION)).unwrap();
        fs::write(root.join(FEED), OLD).unwrap();
        for name in [EXE, DLL, LICENSE] {
            fs::write(root.join(name), "old").unwrap();
        }
        if installed {
            fs::write(root.join("unins000.exe"), "uninstaller").unwrap();
        }
        let data = root.join(LOCAL_DATA);
        let models = data.join("ocr/ppocr-v6");
        let mut saved = Vec::new();
        for tier in ["tiny", "small", "medium"] {
            fs::create_dir_all(models.join(tier)).unwrap();
            for name in ["det.onnx", "rec.onnx", "dict.txt"] {
                let path = models.join(tier).join(name);
                let content = format!("{tier}/{name}");
                fs::write(&path, &content).unwrap();
                saved.push((path, content));
            }
        }
        fs::write(data.join("storage.json"), "preferences").unwrap();
        let install = || Installation::at(&root.join(EXE), OLD);
        let extra = models.join("tiny/personal.pdf");
        fs::write(&extra, "keep").unwrap();
        if installed {
            assert!(matches!(install(), Err(Status::Manual)));
            fs::remove_file(&extra).unwrap();
            if !cfg!(feature = "pro") {
                assert!(matches!(install(), Err(Status::Manual)));
                continue;
            }
        }
        let pending = install()
            .unwrap()
            .download_from(&asset, &Transfer::default(), |sink| sink(&archive))
            .unwrap();
        assert_eq!(pending.portable(), !installed);
        assert!(matches!(&pending.staged, Payload::Files { .. }));
        pending.finish().unwrap();
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "new exe");
        assert_eq!(
            fs::read_to_string(data.join("storage.json")).unwrap(),
            "preferences"
        );
        for (path, content) in saved {
            assert_eq!(fs::read_to_string(path).unwrap(), content);
        }
        if !installed {
            assert_eq!(fs::read_to_string(extra).unwrap(), "keep");
        }
    }
}

// Real ZIP extraction and Windows swaps, confined to a newly created
// disposable directory. The fake executables are text and are never run.
#[test]
fn portable_and_installed_swaps_preserve_documents_and_the_uninstaller() {
    let temp = std::env::temp_dir().join(format!(
        "leaf-update-test-{}-{}",
        std::process::id(),
        crate::update::now()
    ));
    fs::create_dir(&temp).unwrap();
    // The local directory can have a different name from the ZIP root.
    let root = temp.join("PDF Reader");
    fs::create_dir_all(root.join("nsh/assets")).unwrap();
    fs::create_dir_all(root.join("licenses/BUILD_LICENSES")).unwrap();
    let install = || Installation::at(&root.join(EXE), OLD);
    let (asset, archive) = mock_update();
    let prepare = || {
        install()
            .unwrap()
            .download_from(&asset, &Transfer::default(), |sink| {
                for part in archive.chunks(128) {
                    sink(part)?;
                }
                Ok(())
            })
    };
    for (installed, local_data) in [(false, false), (true, false), (true, true)] {
        fs::write(root.join(APP), metadata(VERSION)).unwrap();
        fs::write(root.join(FEED), OLD).unwrap();
        fs::write(root.join(EXE), "old exe").unwrap();
        fs::write(root.join(DLL), "old dll").unwrap();
        fs::write(root.join(LICENSE), "license").unwrap();
        // Windows can preserve the spelling used to launch the program.
        assert!(Installation::at(&root.join(EXE.to_ascii_uppercase()), OLD).is_ok());
        assert!(matches!(
            Installation::at(&root.join("other.exe"), OLD),
            Err(Status::Manual)
        ));
        // Extracting over the old portable release must not remove its binary.
        let legacy = root.join("Glyphly.exe");
        fs::write(&legacy, "legacy exe").unwrap();
        assert!(matches!(install(), Err(Status::Manual)));
        assert_eq!(fs::read_to_string(&legacy).unwrap(), "legacy exe");
        fs::remove_file(legacy).unwrap();
        if installed {
            fs::write(root.join("unins000.exe"), "uninstaller").unwrap();
            fs::write(root.join("unins000.dat"), "state").unwrap();
        }
        let data = root.join(LOCAL_DATA);
        if local_data {
            // Switching on local storage must invalidate an earlier directory swap.
            let before = prepare().unwrap();
            assert!(matches!(before.staged, Payload::Installed(_)));
            fs::create_dir_all(&data).unwrap();
            fs::write(data.join("storage.json"), "retained preferences").unwrap();
            assert_eq!(before.finish(), Err(Status::Manual));
            assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");

            // The retained profile is protected even when AppData is active.
            let pending = prepare().unwrap();
            assert!(!pending.portable());
            assert!(matches!(pending.staged, Payload::Files { .. }));
            let unrelated = data.join("notes.pdf");
            fs::write(&unrelated, "personal").unwrap();
            assert!(matches!(install(), Err(Status::Manual)));
            assert_eq!(pending.finish(), Err(Status::Manual));
            assert_eq!(fs::read_to_string(&unrelated).unwrap(), "personal");
            fs::remove_file(unrelated).unwrap();

            fs::write(data.join("portable.flag"), APP_ID).unwrap();
            fs::write(data.join("storage.json.corrupt"), "recovery").unwrap();
            let mut previous: serde_json::Value = serde_json::from_str(&metadata(VERSION)).unwrap();
            let obsolete = "licenses/retired/previous.txt";
            previous["files"]
                .as_array_mut()
                .unwrap()
                .push(json!(obsolete));
            fs::write(root.join(APP), previous.to_string()).unwrap();
            fs::create_dir(root.join("licenses/retired")).unwrap();
            fs::write(root.join(obsolete), "old license").unwrap();
        }
        let invalid = install()
            .unwrap()
            .download_from(&asset, &Transfer::default(), |sink| {
                sink(&vec![0; archive.len()])
            });
        assert!(matches!(invalid, Err(Status::Invalid)));
        let job = Transfer::default();
        let partial = install().unwrap().download_from(&asset, &job, |sink| {
            sink(&archive[..128])?;
            job.cancel();
            sink(&archive[128..])
        });
        assert!(matches!(partial, Err(Status::Idle)));
        let offline = install()
            .unwrap()
            .download_from(&asset, &Transfer::default(), |_| Err(()));
        assert!(matches!(offline, Err(Status::Network)));
        // Dropping a pending update (cancelled or manual) must not install.
        drop(prepare().unwrap());
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 1);
        let pending = prepare().unwrap();
        fs::write(root.join(FEED), "changed after download").unwrap();
        assert_eq!(pending.finish(), Err(Status::Manual));
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
        fs::write(root.join(FEED), OLD).unwrap();
        if !installed {
            let pending = prepare().unwrap();
            fs::write(root.join(OTHER_EXE), "another edition").unwrap();
            assert!(matches!(install(), Err(Status::Manual)));
            assert_eq!(pending.finish(), Err(Status::Manual));
            assert_eq!(fs::read_to_string(root.join(DLL)).unwrap(), "old dll");
            assert_eq!(
                fs::read_to_string(root.join(OTHER_EXE)).unwrap(),
                "another edition"
            );
            fs::remove_file(root.join(OTHER_EXE)).unwrap();
            let pending = prepare().unwrap();
            fs::write(root.join("unins001.dat"), "installed meanwhile").unwrap();
            assert_eq!(pending.finish(), Err(Status::Manual));
            fs::remove_file(root.join("unins001.dat")).unwrap();
            // A file not owned by this version may collide with a new license.
            let mut without_license: serde_json::Value =
                serde_json::from_str(&metadata(VERSION)).unwrap();
            without_license["files"].as_array_mut().unwrap().pop();
            fs::write(root.join(APP), without_license.to_string()).unwrap();
            fs::write(root.join(LICENSE), "personal").unwrap();
            assert_eq!(prepare().unwrap().finish(), Err(Status::Manual));
            assert_eq!(fs::read_to_string(root.join(LICENSE)).unwrap(), "personal");
            fs::write(root.join(APP), metadata(VERSION)).unwrap();
        }
        let staged = prepare().unwrap();
        assert_eq!(staged.portable(), !installed);
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
        let document = root.join("licenses/notes.pdf");
        fs::write(&document, "my notes").unwrap();
        if installed {
            assert!(matches!(install(), Err(Status::Manual)));
            assert_eq!(staged.finish(), Err(Status::Manual));
            assert_eq!(fs::read_to_string(&document).unwrap(), "my notes");
            fs::remove_file(&document).unwrap();
            let pending = prepare().unwrap();
            if local_data {
                pending.finish().unwrap();
            } else {
                // A handle owned by this process keeps the old installation
                // intact until NSH releases the reader and runs the exit hook.
                let lock = File::options()
                    .read(true)
                    .share_mode(1)
                    .open(root.join(DLL))
                    .unwrap();
                pending.finish().unwrap();
                assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
                drop(lock);
                nsh_core::restart::run_at_exit();
            }
        } else {
            // A locked executable fails at the *last* exchange. All previous
            // files, including metadata, must roll back before another try.
            let personal = root.join("我的手册.pdf");
            fs::write(&personal, "unrelated").unwrap();
            let lock = File::options()
                .read(true)
                .share_mode(0)
                .open(root.join(EXE))
                .unwrap();
            assert_eq!(staged.finish(), Err(Status::Manual));
            drop(lock);
            assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
            assert_eq!(fs::read_to_string(root.join(DLL)).unwrap(), "old dll");
            assert_eq!(
                fs::read_to_string(root.join(APP)).unwrap(),
                metadata(VERSION)
            );
            assert_eq!(fs::read_to_string(root.join(FEED)).unwrap(), OLD);
            let staged = prepare().unwrap();
            fs::create_dir(root.join("personal")).unwrap();
            fs::write(root.join("personal/notes.txt"), "new notes").unwrap();
            staged.finish().unwrap();
            assert_eq!(fs::read_to_string(&document).unwrap(), "my notes");
            assert_eq!(fs::read_to_string(&personal).unwrap(), "unrelated");
            assert_eq!(
                fs::read_to_string(root.join("personal/notes.txt")).unwrap(),
                "new notes"
            );
            fs::remove_file(document).unwrap();
            fs::remove_file(personal).unwrap();
            fs::remove_dir_all(root.join("personal")).unwrap();
        }
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "new exe");
        assert_eq!(fs::read_to_string(root.join(DLL)).unwrap(), "new dll");
        if installed {
            assert_eq!(
                fs::read_to_string(root.join("unins000.exe")).unwrap(),
                "uninstaller"
            );
            assert_eq!(
                fs::read_to_string(root.join("unins000.dat")).unwrap(),
                "state"
            );
        }
        if local_data {
            assert_eq!(
                fs::read_to_string(data.join("storage.json")).unwrap(),
                "retained preferences"
            );
            assert_eq!(
                fs::read_to_string(data.join("portable.flag")).unwrap(),
                APP_ID
            );
            assert_eq!(
                fs::read_to_string(data.join("storage.json.corrupt")).unwrap(),
                "recovery"
            );
            assert!(!root.join("licenses/retired").exists());
            let next = Package::parse(&fs::read(root.join(APP)).unwrap(), NEW).unwrap();
            assert!(matches!(next.installed_swap(&root, false), Ok(Swap::Files)));
        }
    }
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn portable_cleanup_preserves_uncommitted_backups_and_personal_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let personal = root.join(".nsh-updater-old-123-pdf-reader.exe");
    fs::write(&personal, "keep").unwrap();
    let failed = root.join(".pdf-reader-update-failed");
    let done = root.join(".pdf-reader-update-done");
    for path in [&failed, &done] {
        fs::create_dir(path).unwrap();
        fs::write(path.join(EXE), "backup").unwrap();
        fs::write(path.join(DLL), "backup").unwrap();
    }
    fs::write(done.join("committed"), APP_ID).unwrap();
    fs::write(done.join("notes.pdf"), "keep").unwrap();
    assert!(portable::detect(root, true).unwrap());
    assert!(personal.is_file() && done.join("notes.pdf").is_file());
    for file in [EXE, DLL] {
        assert!(failed.join(file).is_file());
        assert!(!done.join(file).exists());
    }
    // An installed copy with a local profile uses the same binary backups.
    fs::write(root.join("unins000.exe"), "uninstaller").unwrap();
    fs::write(done.join("committed"), APP_ID).unwrap();
    fs::write(done.join(EXE), "backup").unwrap();
    assert!(!portable::detect(root, true).unwrap());
    assert!(!done.join(EXE).exists());
    assert!(root.join("unins000.exe").is_file());
}

#[test]
fn bundled_license_names_allow_libstdcpp_without_permitting_extra_programs() {
    let package = metadata(VERSION);
    for (name, allowed) in [
        (
            "licenses/BUILD_LICENSES/cibw_musl/libgcc_and_libstdc++.txt",
            true,
        ),
        ("licenses/../evil.txt", false),
        ("licenses/README.exe", false),
        ("licenses/file.txt:stream.txt", false),
        ("Data/Pro/ocr/ppocr-v6/tiny/det.onnx", false),
        ("Data/Pro/ocr/ppocr-v6/small/dict.txt", false),
        ("Data/Pro/storage.json", false),
        ("Data/Lite/storage.json", false),
    ] {
        assert_eq!(
            Package::parse(package.replace(LICENSE, name).as_bytes(), VERSION).is_some(),
            allowed
        );
    }
}

// Invoked again after signing by build.ps1. Test an extracted, disposable
// copy, never the directory which is about to be published.
#[test]
fn signed_distribution_is_installable() {
    let Some(dir) = std::env::var_os("LEAF_TEST_RELEASE").map(PathBuf::from) else {
        return;
    };
    let raw = crate::update::CONFIG.expect("a signed release requires a feed");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("便携版 PDF Reader");
    let source = dir.join(if cfg!(target_arch = "aarch64") {
        format!("{ARCHIVE_ROOT}-arm64")
    } else {
        ARCHIVE_ROOT.to_string()
    });
    let metadata = Package::parse(&fs::read(source.join(APP)).unwrap(), VERSION).unwrap();
    for name in &metadata.files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(source.join(name), path).unwrap();
    }
    let exe = root.join(EXE);
    fs::write(&exe, "previous executable").unwrap();
    fs::write(root.join("manual.pdf"), "personal").unwrap();
    let install = Installation::at(&exe, raw).expect("real installation rejected");
    let mut simulated: serde_json::Value = serde_json::from_str(raw).unwrap();
    simulated["version"] = json!("0.0.0");
    let config = Config::parse(simulated.to_string().as_bytes()).unwrap();
    assert!(config.public_key.is_some());
    let name = if cfg!(feature = "pro") {
        "PDF Reader Pro"
    } else {
        "PDF Reader"
    };
    assert_eq!(config.name.as_deref(), Some(name));
    let manifest = fs::read(dir.join(MANIFEST_NAME)).unwrap();
    let signature = fs::read(dir.join(format!("{MANIFEST_NAME}.sig"))).unwrap();
    let offer = crate::update::offer(&config, &manifest, Some(&signature))
        .unwrap()
        .unwrap();
    assert_eq!(offer.version, VERSION);
    let cpu = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let filename = format!("{ARCHIVE_ROOT}-{VERSION}-windows-{cpu}.zip");
    assert_eq!(offer.url.rsplit('/').next(), Some(filename.as_str()));
    let archive = fs::read(dir.join(filename)).unwrap();
    let pending = install
        .download_from(&offer, &Transfer::default(), |sink| {
            for part in archive.chunks(64 * 1024) {
                sink(part)?;
            }
            Ok(())
        })
        .expect("the actual signed archive must verify");
    assert!(pending.portable());
    pending.finish().unwrap();
    assert_eq!(
        fs::read_to_string(root.join("manual.pdf")).unwrap(),
        "personal"
    );
    for name in &metadata.files {
        assert_eq!(
            nsh_updater::sha256(&fs::read(root.join(name)).unwrap()),
            nsh_updater::sha256(&fs::read(source.join(name)).unwrap()),
            "{name}"
        );
    }
    println!("Verified and installed the signed portable distribution for {VERSION}");
}

#[test]
fn patch_or_full_zip_preserves_user_files_and_honors_cancel() {
    use nsh_updater::{Delta, delta, sha256};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Reader");
    fs::create_dir_all(root.join("nsh/assets")).unwrap();
    fs::create_dir_all(root.join("licenses/BUILD_LICENSES")).unwrap();
    for (name, content) in [
        (APP, metadata(VERSION)),
        (FEED, OLD.into()),
        (EXE, "old exe".into()),
        (DLL, "old dll".into()),
        (LICENSE, "license".into()),
    ] {
        fs::write(root.join(name), content).unwrap();
    }
    let mut base = vec![];
    let mut d = Delta::default();
    d.base = delta::base(&root, &mut base).unwrap();
    d.from = VERSION.into();
    d.url = "https://updates.invalid/patch".into();
    let (mut asset, archive) = mock_update();
    asset.url = "https://updates.invalid/full".into();
    zip::ZipArchive::new(Cursor::new(&archive))
        .unwrap()
        .extract(tmp.path())
        .unwrap();
    let mut tree = vec![];
    d.result = delta::tree(&tmp.path().join(ARCHIVE_ROOT), &mut tree).unwrap();
    let mut bytes = vec![];
    delta::make(&base, &tree, &mut bytes).unwrap();
    d.size = bytes.len() as u64;
    d.sha256 = sha256(&bytes);
    assert!(d.size < asset.size.unwrap());
    // Inno Setup files must not change the base hash of an installed release.
    for name in ["unins000.exe", "unins000.dat"] {
        fs::write(root.join(name), "installer").unwrap();
    }
    let installed = Installation::at(&root.join(EXE), OLD).unwrap();
    assert!(matches!(installed.swap, Swap::Directory));
    asset.delta = Some(d.clone());
    let staged = installed
        .download_with(&asset, &Transfer::default(), |url, _, sink| {
            assert_eq!(url, d.url);
            sink(&bytes)
        })
        .unwrap();
    drop(staged);
    for name in ["unins000.exe", "unins000.dat"] {
        fs::remove_file(root.join(name)).unwrap();
    }
    fs::write(root.join("manual.pdf"), "keep").unwrap();
    fs::create_dir_all(root.join(LOCAL_DATA)).unwrap();
    fs::write(root.join(LOCAL_DATA).join("storage.json"), "prefs").unwrap();
    for case in [
        "cancel",
        "mismatch",
        "corrupt",
        "bad-result",
        "network",
        "ok",
    ] {
        let job = Transfer::default();
        let mut patch = d.clone();
        if case == "mismatch" {
            patch.base.clear()
        }
        if case == "bad-result" {
            patch.result.clear()
        }
        asset.delta = Some(patch);
        let mut urls = vec![];
        let pending = Installation::at(&root.join(EXE), OLD)
            .unwrap()
            .download_with(&asset, &job, |url, _, sink| {
                urls.push(url.to_owned());
                if url == asset.url {
                    return sink(&archive);
                }
                match case {
                    "cancel" => job.cancel(),
                    "network" => return Err(()),
                    "corrupt" => return sink(b"wrong"),
                    _ => {}
                }
                sink(&bytes)
            });
        if case == "cancel" {
            assert!(matches!(pending, Err(Status::Idle)));
            assert_eq!(urls, [d.url.clone()]);
            continue;
        }
        let pending = pending.unwrap();
        if case == "ok" {
            assert_eq!(urls, [d.url.clone()]);
            pending.finish().unwrap();
        } else if case == "mismatch" {
            assert_eq!(urls, [asset.url.clone()]);
        } else {
            assert_eq!(urls, [d.url.clone(), asset.url.clone()]);
        }
    }
    assert_eq!(fs::read(root.join(EXE)).unwrap(), b"new exe");
    assert_eq!(fs::read(root.join("manual.pdf")).unwrap(), b"keep");
    assert_eq!(
        fs::read(root.join(LOCAL_DATA).join("storage.json")).unwrap(),
        b"prefs"
    );
}
