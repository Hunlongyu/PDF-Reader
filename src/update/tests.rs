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
    if let Some(raw) = CONFIG {
        let config = Config::parse(raw.as_bytes()).unwrap();
        assert_eq!(config.version, VERSION);
        assert_eq!(config.id, APP_ID);
        assert!(config.manifest_url().starts_with("https://"));
        assert!(page().is_some());
    } else {
        assert_eq!(check(&Transfer::default()), Err(Status::Unconfigured));
    }
    assert_eq!(PAGE, page());
}

#[test]
fn signature_identity_platform_and_version_must_all_match() {
    // Public RFC 8032 test vector 1. Used only in this offline fixture.
    const SEED: &str = "nWGxne/9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A=";
    let config = Config::parse(
        json!({
            "id": APP_ID, "version": "0.1.30", "url": "https://updates.invalid/latest.json",
            "publicKey": "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let make = |id, version, platform: &str| {
        json!({
            "id": id, "version": version, "platforms": { (platform): {
                "url": "PDF-Reader.zip", "size": 4, "sha256": nsh_updater::sha256(b"test")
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
        "https://updates.invalid/PDF-Reader.zip"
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
