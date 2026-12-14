//! Release tooling only. Keep the NSH secret file outside the project.
#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("The Windows update manifest must be signed on Windows.")
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use nsh_updater::{Config, Manifest, platform};
    use std::{
        env, fs,
        io::{Cursor, Read},
        path::PathBuf,
    };
    let mut args = env::args_os().skip(1);
    let dir = PathBuf::from(args.next().ok_or("Expected a release directory")?);
    let key = args
        .next()
        .ok_or("Expected the path of the NSH .secret file")?;
    if args.next().is_some() {
        return Err("Expected only a release directory and a key file".into());
    }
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
    let config_path = format!("{folder}/nsh/assets/nsh-updater.json");
    let raw_config = fs::read(dir.join(&config_path))?;
    let config = Config::parse(&raw_config)?;
    if target != "windows-x86_64"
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
    let bytes = fs::read(dir.join(manifest_name))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    let asset = manifest.platforms.get(&target).ok_or("Missing platform")?;
    let filename = format!("{folder}-{}-{target}.zip", config.version);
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
