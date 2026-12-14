//! Service keys belong to the current OS user. Call these synchronous
//! operations off the UI thread, since the keyring may need unlocking.
//! Accounts are scoped by provider and endpoint digest, never a raw URL.

const SERVICE: &str = "org.hunlongyu.leafreader.pro";
// Match the maximum generic credential size on Windows on all platforms.
const MAX_BYTES: usize = 2560;

fn validate_account(account: &str) -> Result<(), ()> {
    if (1..=128).contains(&account.len())
        && account.as_bytes()[0].is_ascii_alphanumeric()
        && account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        Ok(())
    } else {
        Err(())
    }
}

fn validate_key(value: &str) -> Result<(), ()> {
    if value.len() > MAX_BYTES || value.chars().any(char::is_control) {
        return Err(());
    }
    Ok(())
}

/// A missing credential is distinct from an unavailable or locked keyring.
pub fn read(account: &str) -> Result<Option<String>, ()> {
    validate_account(account)?;
    decode(platform::read(account)?)
}

fn decode(value: Option<Vec<u8>>) -> Result<Option<String>, ()> {
    let Some(bytes) = value else {
        return Ok(None);
    };
    let key = String::from_utf8(bytes).map_err(|_| ())?;
    validate_key(&key)?;
    Ok((!key.is_empty()).then_some(key))
}

/// An empty key removes the credential. Removing an absent key is harmless.
pub fn write(account: &str, value: &str) -> Result<(), ()> {
    validate_account(account)?;
    validate_key(value)?;
    platform::write(account, value)
}

#[cfg(windows)]
mod platform {
    use super::{MAX_BYTES, SERVICE};
    use windows::{
        Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*},
        core::{HSTRING, PWSTR},
    };

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>, ()> {
        let target = HSTRING::from(format!("{SERVICE}/{account}"));
        let mut raw = std::ptr::null_mut();
        // SAFETY: target lives through the call. CredReadW returns a single
        // allocation including the blob, released after copying its contents.
        unsafe {
            if let Err(error) = CredReadW(&target, CRED_TYPE_GENERIC, None, &mut raw) {
                return if error.code() == ERROR_NOT_FOUND.to_hresult() {
                    Ok(None)
                } else {
                    Err(())
                };
            }
            let entry = raw.as_ref().ok_or(())?;
            let size = entry.CredentialBlobSize as usize;
            let result = if size == 0 {
                Ok(None)
            } else if entry.CredentialBlob.is_null() || size > MAX_BYTES {
                Err(())
            } else {
                Ok(Some(
                    std::slice::from_raw_parts(entry.CredentialBlob, size).to_vec(),
                ))
            };
            CredFree(raw.cast());
            result
        }
    }

    pub(super) fn write(account: &str, value: &str) -> Result<(), ()> {
        let target = HSTRING::from(format!("{SERVICE}/{account}"));
        if value.is_empty() {
            // SAFETY: the generic credential's target is NUL-terminated.
            return match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
                Err(_) => Err(()),
            };
        }
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr().cast_mut()),
            CredentialBlob: value.as_ptr().cast_mut(),
            CredentialBlobSize: value.len() as u32,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: CredWriteW reads the target and raw UTF-8 bytes synchronously
        // and never modifies the input buffers despite the mutable field types.
        unsafe { CredWriteW(&credential, 0) }.map_err(|_| ())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::SERVICE;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>, ()> {
        match generic_password(PasswordOptions::new_generic_password(SERVICE, account)) {
            Ok(key) => Ok(Some(key)),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(()),
        }
    }

    pub(super) fn write(account: &str, value: &str) -> Result<(), ()> {
        if value.is_empty() {
            return match delete_generic_password(SERVICE, account) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(()),
            };
        }
        set_generic_password(SERVICE, account, value.as_bytes()).map_err(|_| ())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::SERVICE;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    fn invoke(account: &str, action: &str, input: Option<&str>) -> Result<Option<Vec<u8>>, ()> {
        // Use the system tool directly. API keys only travel over pipes.
        let mut command = Command::new("/usr/bin/secret-tool");
        command.arg(action);
        if input.is_some() {
            command.arg("--label=PDF Reader Pro");
        }
        let mut child = command
            .args(["application", SERVICE, "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ())?;
        if let Some(key) = input
            && child
                .stdin
                .take()
                .ok_or(())?
                .write_all(key.as_bytes())
                .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(());
        }
        let output = child.wait_with_output().map_err(|_| ())?;
        match output.status.code() {
            Some(0) => Ok(Some(output.stdout)),
            // lookup and clear exit 1 silently when no matching item exists.
            Some(1) if input.is_none() && output.stderr.is_empty() => Ok(None),
            _ => Err(()),
        }
    }

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>, ()> {
        invoke(account, "lookup", None)
    }

    pub(super) fn write(account: &str, value: &str) -> Result<(), ()> {
        if value.is_empty() {
            invoke(account, "clear", None)?;
        } else {
            invoke(account, "store", Some(value))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names_cannot_be_options_or_raw_urls() {
        assert!(validate_account("ai-12ba35ef4").is_ok());
        assert!(validate_account("translate.abc_123").is_ok());
        for account in [
            "",
            "https://example.com",
            "--help",
            "a\0b",
            &"a".repeat(129),
        ] {
            assert!(validate_account(account).is_err());
        }
    }

    #[test]
    fn validate_credentials_without_touching_the_system_store() {
        assert!(validate_key("").is_ok());
        assert!(validate_key(&"k".repeat(MAX_BYTES)).is_ok());
        assert!(validate_key(&"k".repeat(MAX_BYTES + 1)).is_err());
        assert!(validate_key("bad\r\nheader").is_err());
        assert!(validate_key("bad\0key").is_err());
    }

    #[test]
    fn empty_and_invalid_keyring_results_are_distinct() {
        assert_eq!(decode(None), Ok(None));
        assert_eq!(decode(Some(Vec::new())), Ok(None));
        assert_eq!(
            decode(Some(b"api-key".to_vec())),
            Ok(Some("api-key".into()))
        );
        assert!(decode(Some(vec![0xff])).is_err());
        assert!(decode(Some(b"invalid\n".to_vec())).is_err());
    }
}
