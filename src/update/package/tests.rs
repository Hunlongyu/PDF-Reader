use super::*;
use serde_json::json;
use std::io::Cursor;
use zip::{ZipWriter, write::SimpleFileOptions};

const OLD: &str = concat!(
    r#"{"id":"org.hunlongyu.leafreader","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","github":"test/reader"}"#
);
const NEW: &str = "9.0.1";
const LICENSE: &str = "licenses/BUILD_LICENSES/pdfium.txt";

fn metadata(version: &str) -> String {
    json!({"id":APP_ID, "version":version, "files":[EXE,DLL,APP,FEED,LICENSE]}).to_string()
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
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (file, content) in [
        (EXE, "new exe".to_string()),
        (DLL, "new dll".into()),
        (APP, metadata(NEW)),
        (LICENSE, "license".into()),
        (FEED, OLD.replace(VERSION, NEW)),
    ] {
        zip.start_file(format!("PDF-Reader/{file}"), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let mut asset = Available::default();
    asset.version = NEW.into();
    asset.size = Some(archive.len() as u64);
    asset.sha256 = Some(nsh_updater::sha256(&archive));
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
    for installed in [false, true] {
        fs::write(root.join(APP), metadata(VERSION)).unwrap();
        fs::write(root.join(FEED), OLD).unwrap();
        fs::write(root.join(EXE), "old exe").unwrap();
        fs::write(root.join(DLL), "old dll").unwrap();
        fs::write(root.join(LICENSE), "license").unwrap();
        // Windows can preserve the spelling used to launch the program.
        assert!(Installation::at(&root.join("PDF-Reader.exe"), OLD).is_ok());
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
            prepare().unwrap().finish().unwrap();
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
    let source = dir.join(ARCHIVE_ROOT);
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
    assert_eq!(config.name.as_deref(), Some("PDF Reader"));
    let manifest = fs::read(dir.join("latest.json")).unwrap();
    let signature = fs::read(dir.join("latest.json.sig")).unwrap();
    let offer = crate::update::offer(&config, &manifest, Some(&signature))
        .unwrap()
        .unwrap();
    assert_eq!(offer.version, VERSION);
    let filename = format!("PDF-Reader-{VERSION}-windows-x86_64.zip");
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
