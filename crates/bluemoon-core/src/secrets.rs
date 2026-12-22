//! The key vault: Windows Credential Manager, with an environment override.
//!
//! Keys live under `bluemoon/<provider>` in the user's credential store
//! (DPAPI-encrypted by Windows), never in a config file. Any provider can be
//! pointed at an environment variable instead - `BLUEMOON_KEY_ENV_<PROVIDER>`
//! or the CLI's `--key-env` - which wins over the vault.
//!
//! Every log line, error and web response that could echo a key goes through
//! [`scrub_secrets`].

/// Read a key: the env override first, then the vault.
pub fn get_key(provider: &str) -> Result<Option<String>, String> {
    if let Some(var) = key_env_override(provider) {
        if let Ok(v) = std::env::var(&var) {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
    }
    vault_read(provider)
}

/// Read a key from the vault only: the key that the user pasted.
pub fn stored_key(provider: &str) -> Option<String> {
    vault_read(provider)
        .ok()
        .flatten()
        .filter(|k| !k.trim().is_empty())
}

/// The environment variable configured to override this provider, if any.
pub fn key_env_override(provider: &str) -> Option<String> {
    let var = format!(
        "BLUEMOON_KEY_ENV_{}",
        provider.to_ascii_uppercase().replace('-', "_")
    );
    std::env::var(&var).ok().filter(|v| !v.trim().is_empty())
}

/// Store a key in the vault.
pub fn set_key(provider: &str, secret: &str) -> Result<(), String> {
    vault_write(provider, secret)
}

/// Delete a key from the vault (missing is not an error).
pub fn delete_key(provider: &str) -> Result<(), String> {
    vault_delete(provider)
}

/// Remove every known secret from `text`: the given values and anything that
/// looks like a token.
pub fn scrub_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        if s.len() >= 4 {
            out = out.replace(s, "[redacted]");
        }
    }
    bluemoon_core_patterns::redact(&out)
}

/// The token-shaped redaction shared with the trace store: kept in one place
/// so every surface scrubs the same way.
mod bluemoon_core_patterns {
    pub fn redact(text: &str) -> String {
        crate::trace::redact(text)
    }
}

// ---------------------------------------------------------------------------
// Windows Credential Manager
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn target(provider: &str) -> String {
    format!("bluemoon/{provider}")
}

#[cfg(windows)]
fn vault_write(provider: &str, secret: &str) -> Result<(), String> {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
    let target = target(provider);
    let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut user_w: Vec<u16> = "bluemoon"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut blob = secret.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_w.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: Default::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user_w.as_mut_ptr()),
    };
    // SAFETY: cred points to live buffers for the duration of the call.
    match unsafe { CredWriteW(&cred, 0) } {
        Ok(()) => Ok(()),
        Err(e) => Err(format!("Credential Manager refused the key: {e}")),
    }
}

#[cfg(windows)]
fn vault_read(provider: &str) -> Result<Option<String>, String> {
    use windows::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };
    let target = target(provider);
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: CredReadW fills `cred` with an allocation we must CredFree.
    let ok = unsafe {
        CredReadW(
            windows::core::PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            0,
            &mut cred,
        )
    };
    if ok.is_err() {
        // ERROR_NOT_FOUND is the ordinary "no key stored" answer.
        return Ok(None);
    }
    // SAFETY: cred is a valid CREDENTIALW from CredReadW.
    let secret = unsafe {
        let c = &*cred;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let s = String::from_utf8_lossy(bytes).into_owned();
        CredFree(cred.cast());
        s
    };
    Ok(Some(secret))
}

#[cfg(windows)]
fn vault_delete(provider: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let target = target(provider);
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: plain target string; not-found is fine.
    let _ = unsafe {
        CredDeleteW(
            windows::core::PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            0,
        )
    };
    Ok(())
}

#[cfg(not(windows))]
fn vault_write(_provider: &str, _secret: &str) -> Result<(), String> {
    Err(
        "the key vault is Windows Credential Manager; on this OS use an environment variable"
            .into(),
    )
}

#[cfg(not(windows))]
fn vault_read(_provider: &str) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(windows))]
fn vault_delete(_provider: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_removes_known_secrets_and_token_shapes() {
        let text = "error calling provider with sk-abc12345def67890 and my-own-key-42";
        let out = scrub_secrets(text, &["my-own-key-42"]);
        assert!(!out.contains("sk-abc12345"));
        assert!(!out.contains("my-own-key-42"));
        assert!(out.contains("[redacted]"));
        assert!(out.contains("error calling provider"));
    }

    #[test]
    fn short_secrets_are_left_alone_to_avoid_over_redaction() {
        assert_eq!(scrub_secrets("the key is abc", &["abc"]), "the key is abc");
    }

    #[test]
    fn env_override_wins() {
        std::env::set_var("BLUEMOON_KEY_ENV_MYPROVIDER", "MY_TEST_KEY_VAR");
        std::env::set_var("MY_TEST_KEY_VAR", "from-env");
        assert_eq!(get_key("myprovider").unwrap(), Some("from-env".to_string()));
        std::env::remove_var("MY_TEST_KEY_VAR");
        std::env::remove_var("BLUEMOON_KEY_ENV_MYPROVIDER");
    }

    #[cfg(windows)]
    #[test]
    fn credential_manager_roundtrip_under_a_scratch_name() {
        let provider = "__bluemoon_test__";
        set_key(provider, "canary-value-123").expect("write");
        assert_eq!(
            get_key(provider).unwrap(),
            Some("canary-value-123".to_string())
        );
        delete_key(provider).expect("delete");
        assert_eq!(get_key(provider).unwrap(), None);
    }
}
