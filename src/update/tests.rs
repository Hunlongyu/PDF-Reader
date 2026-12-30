use super::*;
use serde_json::json;

#[test]
fn checks_are_delayed_a_day_but_recover_from_clock_changes() {
    assert!(due(None, 10));
    assert!(!due(Some(12), 11 + DAY));
    assert!(due(Some(12), 12 + DAY));
    assert!(due(Some(120), 10));
}

#[test]
fn build_config_is_consistent_with_this_binary() {
    if CONFIG.is_some() || DEBUG_CHECK {
        let config = feed().unwrap();
        assert_eq!(config.version, VERSION);
        assert_eq!(config.id, APP_ID);
        assert!(matches_channel(&config));
        assert!(page().is_some());
    } else {
        assert_eq!(check(&Transfer::default()), Err(Status::Unconfigured));
    }
    assert_eq!(PAGE.or(DEBUG_CHECK.then_some(RELEASES)), page());
}

#[cfg(all(debug_assertions, target_arch = "x86_64"))]
#[test]
fn unconfigured_debug_uses_manual_checks_only() {
    if CONFIG.is_some() || PAGE.is_some() {
        return;
    }
    assert_eq!((CAN_CHECK, CAN_INSTALL), (true, false));
    let config = feed().unwrap();
    assert_eq!(
        config.manifest_url(),
        format!("{RELEASES}/download/{MANIFEST_NAME}")
    );
    assert_eq!(
        signature_url(&config),
        Some(format!("{RELEASES}/download/{MANIFEST_NAME}.sig"))
    );
    let job = Transfer::default();
    job.cancel();
    assert_eq!(check(&job), Err(Status::Idle));
}

#[test]
fn edition_selects_its_own_manifest_and_signature() {
    let source = |name| {
        Config::parse(
            json!({
                "id": APP_ID, "version": VERSION,
                "url": format!("https://updates.invalid/{name}"),
                "publicKey": include_str!("../../assets/windows-update.pub").trim()
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    };
    let (expected, other) = if cfg!(target_arch = "aarch64") {
        (MANIFEST_NAME, "latest.json")
    } else if cfg!(feature = "pro") {
        ("latest-pro.json", "latest.json")
    } else {
        ("latest.json", "latest-pro.json")
    };
    assert_eq!(MANIFEST_NAME, expected);
    assert!(matches_channel(&source(expected)));
    assert_eq!(
        signature_url(&source(expected)),
        Some(format!("https://updates.invalid/{expected}.sig"))
    );
    assert!(!matches_channel(&source(other)));
    let github = Config::parse(
        json!({
            "id": APP_ID, "version": VERSION, "github": "test/reader"
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        matches_channel(&github),
        !cfg!(any(feature = "pro", target_arch = "aarch64"))
    );
}

#[test]
fn signature_identity_platform_and_version_must_all_match() {
    // Public RFC 8032 test vector 1. Used only in this offline fixture.
    const SEED: &str = "nWGxne/9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A=";
    let config = Config::parse(
        json!({
            "id": APP_ID, "version": "0.1.30", "url": format!("https://updates.invalid/{MANIFEST_NAME}"),
            "publicKey": "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let filename = if cfg!(feature = "pro") {
        "PDF-Reader-Pro.zip"
    } else {
        "PDF-Reader.zip"
    };
    let make = |id, version, platform: &str| {
        json!({
            "id": id, "version": version, "platforms": { (platform): {
                "url": filename, "size": 4, "sha256": nsh_updater::sha256(b"test")
            }}
        })
        .to_string()
        .into_bytes()
    };
    let signed = |bytes: &[u8]| {
        let signature = nsh_updater::sign(SEED, bytes).unwrap();
        offer(&config, bytes, Some(signature.as_bytes()))
    };
    let platform = nsh_updater::platform();
    let target = platform.as_str();
    let other = match target {
        "windows-x86_64" => "windows-aarch64",
        "windows-aarch64" => "windows-x86_64",
        _ => panic!("unexpected Windows target: {target}"),
    };
    let valid = make(APP_ID, "0.1.31", target);
    assert_eq!(
        signed(&valid).unwrap().unwrap().url,
        format!("https://updates.invalid/{filename}")
    );
    assert_eq!(offer(&config, &valid, None), Err(Status::Invalid));
    assert_eq!(
        offer(&config, &valid, Some(b"bad signature")),
        Err(Status::Invalid)
    );
    assert_eq!(
        signed(&make("unrelated", "0.1.31", target)),
        Err(Status::Invalid)
    );
    let other_id = if cfg!(feature = "pro") {
        "org.hunlongyu.leafreader"
    } else {
        "org.hunlongyu.leafreader.pro"
    };
    assert_eq!(
        signed(&make(other_id, "0.1.31", target)),
        Err(Status::Invalid)
    );
    assert_eq!(signed(&make(APP_ID, "0.1.31", other)), Err(Status::Invalid));
    for older in ["0.1.29", "0.1.30"] {
        assert_eq!(signed(&make(APP_ID, older, target)), Ok(None));
    }
}

#[test]
fn cancelled_jobs_cannot_report_progress_or_publish_a_stale_result() {
    let old = Transfer::default();
    old.received(1_048_576).unwrap();
    assert_eq!(old.progress(Some(4_194_304)), "25%");
    assert_eq!(old.progress(None), "1.0 MiB");
    old.cancel();
    let retry = Transfer::default();
    assert!(old.received(4_194_304).is_err());
    assert!(!old.active());
    assert_eq!(old.progress(Some(4_194_304)), "25%");
    assert!(retry.active());
    assert_eq!(retry.progress(Some(1024)), "0%");
    assert_eq!(
        fetch("https://updates.invalid/", 10, &old),
        Err(Status::Idle)
    );
}
