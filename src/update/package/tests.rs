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

// Real NSH ZIP extraction and Windows swaps, confined to a newly created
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
        // An ordinary quit must discard the staged files without installing.
        drop(prepare().unwrap());
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 1);
        let staged = prepare().unwrap();
        assert_eq!(fs::read_to_string(root.join(EXE)).unwrap(), "old exe");
        let document = root.join("licenses/notes.pdf");
        fs::write(&document, "my notes").unwrap();
        assert!(matches!(install(), Err(Status::Manual)));
        assert_eq!(staged.finish(), Err(Status::Manual));
        assert_eq!(fs::read_to_string(&document).unwrap(), "my notes");
        fs::remove_file(&document).unwrap();
        prepare().unwrap().finish().unwrap();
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

// Invoked again after signing by build.ps1. No update is ever installed
// into the staging folder: exercise the actual NSH ZIP path then drop it.
#[test]
fn signed_distribution_is_installable() {
    let Some(dir) = std::env::var_os("LEAF_TEST_RELEASE").map(PathBuf::from) else {
        return;
    };
    let raw = crate::update::CONFIG.expect("a signed release requires a feed");
    let exe = dir.join(ARCHIVE_ROOT).join(EXE);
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
        .expect("NSH must verify and stage the actual signed archive");
    drop(pending);
    assert!(exe.exists());
    println!("Verified installed metadata and staged the signed distribution for {VERSION}");
}
