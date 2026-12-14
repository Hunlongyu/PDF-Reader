use std::{env, fs, path::PathBuf, process::Command};

fn resource_compiler() -> Option<PathBuf> {
    // scripts/build.ps1 sets this via vcvars64. A plain cargo build may
    // instead have only the Windows SDK's versioned installation folders.
    let compiler = |bin: PathBuf| {
        let native = if env::var("HOST").is_ok_and(|h| h.starts_with("aarch64-")) {
            "arm64"
        } else {
            "x64"
        };
        [native, "x64"]
            .into_iter()
            .map(|dir| bin.join(dir).join("rc.exe"))
            .find(|rc| rc.is_file())
    };
    if let Some(bin) = env::var_os("WindowsSdkVerBinPath")
        && let Some(rc) = compiler(PathBuf::from(bin))
    {
        return Some(rc);
    }
    let sdk = match env::var_os("WindowsSdkDir") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10"),
    };
    fs::read_dir(sdk.join("bin"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let rc = compiler(entry.path())?;
            let version = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            Some((version, rc))
        })
        .max()
        .map(|(_, rc)| rc)
}

fn windows_resources() -> String {
    let (product, executable) = if cfg!(feature = "pro") {
        ("PDF Reader Pro", "pdf-reader-pro")
    } else {
        ("PDF Reader", "pdf-reader")
    };
    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| {
        part.parse::<u16>()
            .expect("Windows version component exceeds 65535")
    });

    // NSH's Windows class loads the application icon by resource ID 1.
    format!(
        r#"1 ICON "assets/pdf-reader.ico"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "{product}"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "{executable}"
            VALUE "OriginalFilename", "{executable}.exe"
            VALUE "ProductName", "{product}"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    )
}

fn main() {
    println!("cargo:rerun-if-changed=assets/pdf-reader.ico");
    println!("cargo:rerun-if-env-changed=WindowsSdkVerBinPath");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let script = out.join("pdf-reader.rc");
    let resource = out.join("pdf-reader.res");
    fs::write(&script, windows_resources()).unwrap();
    let status = Command::new(resource_compiler().unwrap_or_else(|| "rc.exe".into()))
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg(&script)
        .status()
        .expect("Windows SDK rc.exe is required to embed PDF Reader resources");
    assert!(status.success(), "Failed to compile PDF Reader resources");
    println!("cargo:rustc-link-arg-bin=pdf-reader={}", resource.display());
}
