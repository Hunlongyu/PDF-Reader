//! Release tooling only. Keep the NSH secret file outside the project.
#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("The Windows update manifest must be signed on Windows.")
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, path::PathBuf};
    let mut args = env::args_os().skip(1);
    let dir = PathBuf::from(args.next().ok_or("Expected a release directory")?);
    let key = args
        .next()
        .ok_or("Expected the path of the NSH .secret file")?;
    if args.next().is_some() {
        return Err("Expected only a release directory and a key file".into());
    }
    run(dir, &key)
}

#[cfg(windows)]
fn run(dir: std::path::PathBuf, key: &std::ffi::OsStr) -> Result<(), Box<dyn std::error::Error>> {
    use nsh_updater::{Config, Manifest, platform};
    use std::{
        env, fs,
        io::{Cursor, Read},
    };
    // Choose the channel from the compiled edition, never a staged JSON file.
    let (folder, executable, id, name, manifest_name) = if cfg!(feature = "pro") {
        (
            "PDF-Reader-Pro",
            "pdf-reader-pro.exe",
            "org.hunlongyu.leafreader.pro",
            "PDF Reader Pro",
            "latest-pro.json",
        )
    } else {
        (
            "PDF-Reader",
            "pdf-reader.exe",
            "org.hunlongyu.leafreader",
            "PDF Reader",
            nsh_updater::MANIFEST,
        )
    };
    let target = platform();
    let arm = cfg!(target_arch = "aarch64");
    let manifest_name = if arm {
        manifest_name.replace(".json", "-arm64.json")
    } else {
        manifest_name.to_string()
    };
    let staged = if arm {
        format!("{folder}-arm64")
    } else {
        folder.to_string()
    };
    let arch = if arm {
        "windows-arm64"
    } else {
        "windows-x86_64"
    };
    let config_path = format!("{folder}/nsh/assets/nsh-updater.json");
    let raw_config = fs::read(dir.join(&staged).join("nsh/assets/nsh-updater.json"))?;
    let config = Config::parse(&raw_config)?;
    if target
        != (if arm {
            "windows-aarch64"
        } else {
            "windows-x86_64"
        })
        || config.id != id
        || config.name.as_deref() != Some(name)
        || config.version != env!("CARGO_PKG_VERSION")
        || !config
            .manifest_url()
            .ends_with(&format!("/{manifest_name}"))
    {
        return Err("Update configuration does not match the signing tool".into());
    }
    let public = config
        .public_key
        .as_deref()
        .ok_or("Build with -PublicKey first")?;
    let bytes = fs::read(dir.join(&manifest_name))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    let asset = manifest.platforms.get(&target).ok_or("Missing platform")?;
    let filename = format!("{folder}-{}-{arch}.zip", config.version);
    let zip = fs::read(dir.join(&filename))?;
    if config.id != manifest.id
        || config.version != manifest.version
        || manifest.platforms.len() != 1
        || asset.url.rsplit('/').next() != Some(filename.as_str())
        || asset.size != Some(zip.len() as u64)
        || asset.sha256.as_deref() != Some(&nsh_updater::sha256(&zip))
    {
        return Err("Manifest does not describe this release".into());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(&zip))?;
    let mut embedded = Vec::new();
    archive
        .by_name(&config_path)?
        .take(raw_config.len() as u64 + 1)
        .read_to_end(&mut embedded)?;
    if embedded != raw_config
        || !archive
            .by_name(&format!("{folder}/{executable}"))?
            .is_file()
    {
        return Err("Archive does not match the configured edition".into());
    }
    if key == "--prepare-delta" {
        let previous = dir.join("previous");
        let old = fs::read(previous.join(&manifest_name))?;
        nsh_updater::verify(
            public,
            &old,
            &fs::read(previous.join(format!("{manifest_name}.sig")))?,
        )?;
        let prior: Manifest = serde_json::from_slice(&old)?;
        if prior.id != id
            || prior.version == config.version
            || !prior.version.split('.').all(|v| v.parse::<u32>().is_ok())
        {
            return Err("invalid previous release".into());
        }
        let old_asset = prior
            .platforms
            .get(&target)
            .ok_or("missing previous platform")?;
        let old_zip = fs::read(previous.join(format!("{folder}-{}-{arch}.zip", prior.version)))?;
        if old_asset.sha256.as_deref() != Some(&nsh_updater::sha256(&old_zip)) {
            return Err("previous ZIP mismatch".into());
        }
        let mut base = Vec::new();
        let hash = tree(&old_zip, folder, true, &mut base)?;
        let mut result = Vec::new();
        let output = tree(&zip, folder, false, &mut result)?;
        let mut patch = Vec::new();
        nsh_updater::delta::make(&base, &result, &mut patch)?;
        if patch.len() >= zip.len() {
            println!("Using full ZIP: patch is larger");
            return Ok(());
        }
        nsh_updater::delta::apply(&base, &patch[..], std::io::sink(), &output)?;
        let patch_name = format!(
            "{folder}-{}-{arch}-from-{}.zst",
            config.version, prior.version
        );
        let url = format!(
            "{}{patch_name}",
            asset.url.strip_suffix(&filename).ok_or("asset URL")?
        );
        let mut json: serde_json::Value = serde_json::from_slice(&bytes)?;
        json["platforms"][&target]["deltas"] = serde_json::json!([{
            "from":prior.version,"base":hash,"result":output,"url":url,
            "size":patch.len(),"sha256":nsh_updater::sha256(&patch)
        }]);
        fs::write(dir.join(&patch_name), &patch)?;
        fs::write(dir.join(&manifest_name), serde_json::to_vec_pretty(&json)?)?;
        println!(
            "Verified {patch_name}: {} bytes instead of {}",
            patch.len(),
            zip.len()
        );
        return Ok(());
    }
    for delta in &asset.deltas {
        let hash = tree(&zip, folder, false, std::io::sink())?;
        let file = format!("{folder}-{}-{arch}-from-{}.zst", config.version, delta.from);
        if !delta.from.split('.').all(|v| v.parse::<u32>().is_ok())
            || delta.result != hash
            || delta.url
                != format!(
                    "{}{file}",
                    asset.url.strip_suffix(&filename).ok_or("asset URL")?
                )
        {
            return Err("invalid patch target".into());
        }
        let patch = fs::read(dir.join(file))?;
        if delta.size != patch.len() as u64 || delta.sha256 != nsh_updater::sha256(&patch) {
            return Err("invalid patch data".into());
        }
    }
    // CI invokes this already-built executable directly. Never pass a
    // signing seed to cargo, build scripts, the command line or a file.
    let secret = if key == "--from-env" {
        env::var("NSH_SIGNING_KEY")?
    } else {
        fs::read_to_string(key)?
    };
    let signature = nsh_updater::sign(secret.trim(), &bytes)?;
    nsh_updater::verify(public, &bytes, signature.as_bytes())?;
    fs::write(dir.join(format!("{manifest_name}.sig")), signature)?;
    println!("Verified and signed {manifest_name} for {}", config.version);
    Ok(())
}

#[cfg(windows)]
fn tree(
    bytes: &[u8],
    folder: &str,
    base: bool,
    out: impl std::io::Write,
) -> Result<String, Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut remaining = 159 * 1024 * 1024u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        remaining = remaining
            .checked_sub(entry.size())
            .ok_or("oversized archive")?;
        if !entry.is_file()
            || entry.is_symlink()
            || !entry.name()?.starts_with(&format!("{folder}/"))
            || entry.enclosed_name().is_none()
        {
            return Err("unexpected ZIP entry".into());
        }
    }
    zip.extract(tmp.path())?;
    let root = tmp.path().join(folder);
    Ok(if base {
        nsh_updater::delta::base(&root, out)?
    } else {
        nsh_updater::delta::tree(&root, out)?
    })
}

#[cfg(all(test, windows))]
#[test]
fn previous_signed_zip_produces_a_verifiable_patch() -> Result<(), Box<dyn std::error::Error>> {
    use nsh_updater::{Config, platform, sha256, sign};
    use serde_json::json;
    use std::{
        fs,
        io::{Cursor, Write},
    };
    // Public RFC 8032 test vector. No release credentials.
    const SEED: &str = "nWGxne/9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A=";
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let prev = root.join("previous");
    fs::create_dir(&prev)?;
    let (folder, exe, id, name, feed) = if cfg!(feature = "pro") {
        (
            "PDF-Reader-Pro",
            "pdf-reader-pro.exe",
            "org.hunlongyu.leafreader.pro",
            "PDF Reader Pro",
            "latest-pro",
        )
    } else {
        (
            "PDF-Reader",
            "pdf-reader.exe",
            "org.hunlongyu.leafreader",
            "PDF Reader",
            "latest",
        )
    };
    let (suffix, cpu) = if cfg!(target_arch = "aarch64") {
        ("-arm64", "arm64")
    } else {
        ("", "x86_64")
    };
    let manifest = format!("{feed}{suffix}.json");
    let config = |version: &str| {
        json!({"name":name,"id":id,"version":version,"url":format!("https://updates.invalid/{manifest}"),"publicKey":"11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="}).to_string()
    };
    let version = env!("CARGO_PKG_VERSION");
    let staged = root.join(format!("{folder}{suffix}/nsh/assets"));
    fs::create_dir_all(&staged)?;
    fs::write(staged.join("nsh-updater.json"), config(version))?;
    for (dir, v) in [(prev.as_path(), "0.0.1"), (root, version)] {
        let file = format!("{folder}-{v}-windows-{cpu}.zip");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, body) in [
            (exe, format!("exe {v}")),
            ("pdfium.dll", "same".repeat(4096)),
            ("nsh/assets/nsh-updater.json", config(v)),
        ] {
            zip.start_file(
                format!("{folder}/{path}"),
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )?;
            zip.write_all(body.as_bytes())?;
        }
        let zip = zip.finish()?.into_inner();
        fs::write(dir.join(&file), &zip)?;
        let json=json!({"id":id,"version":v,"platforms":{(platform()):{"url":format!("https://updates.invalid/{file}"),"size":zip.len(),"sha256":sha256(&zip)}}}).to_string();
        fs::write(dir.join(&manifest), &json)?;
        if dir == prev {
            fs::write(
                dir.join(format!("{manifest}.sig")),
                sign(SEED, json.as_bytes())?,
            )?;
        }
    }
    run(root.into(), "--prepare-delta".as_ref())?;
    let key = root.join("test.secret");
    fs::write(&key, SEED)?;
    run(root.into(), key.as_os_str())?;
    let data = fs::read(root.join(&manifest))?;
    let sig = fs::read(root.join(format!("{manifest}.sig")))?;
    let from = Config::parse(config("0.0.1").as_bytes())?;
    let offer = from.check(&data, Some(&sig), &platform())?.unwrap();
    let delta = offer.delta.unwrap();
    assert!(delta.size < offer.size.unwrap());
    fs::write(root.join(delta.url.rsplit('/').next().unwrap()), b"corrupt")?;
    assert!(run(root.into(), key.as_os_str()).is_err());
    Ok(())
}
