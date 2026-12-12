//! Release tooling only. Keep the NSH secret file outside the project.
#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("The Windows update manifest must be signed on Windows.")
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use nsh_updater::{Config, MANIFEST, Manifest, SIGNATURE, platform};
    use std::{env, fs, path::PathBuf};
    let mut args = env::args_os().skip(1);
    let dir = PathBuf::from(args.next().ok_or("Expected a release directory")?);
    let key = args
        .next()
        .ok_or("Expected the path of the NSH .secret file")?;
    if args.next().is_some() {
        return Err("Expected only a release directory and a key file".into());
    }
    let config = Config::parse(&fs::read(
        dir.join("PDF-Reader/nsh/assets/nsh-updater.json"),
    )?)?;
    let public = config
        .public_key
        .as_deref()
        .ok_or("Build with -PublicKey first")?;
    let bytes = fs::read(dir.join(MANIFEST))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    let target = platform();
    let asset = manifest.platforms.get(&target).ok_or("Missing platform")?;
    let zip = fs::read(dir.join(format!("PDF-Reader-{}-{target}.zip", config.version)))?;
    if config.id != manifest.id
        || config.version != manifest.version
        || asset.size != Some(zip.len() as u64)
        || asset.sha256.as_deref() != Some(&nsh_updater::sha256(&zip))
    {
        return Err("Manifest does not describe this release".into());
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
    fs::write(dir.join(SIGNATURE), signature)?;
    println!("Verified and signed {MANIFEST} for {}", config.version);
    Ok(())
}
