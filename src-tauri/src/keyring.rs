use std::sync::{Mutex, OnceLock};

use hoster_core::client::SecretToken;
use thiserror::Error;

const KEYRING_SERVICE: &str = "live.micup.hoster";
const KEYRING_ACCOUNT: &str = "micup_live_pat";

static SESSION_PAT: OnceLock<Mutex<Option<SecretToken>>> = OnceLock::new();

fn session_cache() -> &'static Mutex<Option<SecretToken>> {
    SESSION_PAT.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Error)]
pub enum CredentialError {
    #[error("OS keyring error: {0}")]
    Keyring(String),
    #[error("PAT must start with mk_live_")]
    InvalidPrefix,
}

/// Saves a `mk_live_` Personal Access Token in the OS credential store (HC06)
/// and caches it in zeroize-on-drop memory for the current session.
/// Never writes tokens to SQLite, config files, or logs.
pub fn save_pat(token: &SecretToken) -> Result<(), CredentialError> {
    let trimmed = token.expose().trim();
    if !trimmed.starts_with("mk_live_") {
        return Err(CredentialError::InvalidPrefix);
    }
    let clean = SecretToken::new(trimmed);
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    entry
        .set_password(clean.expose())
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    *session_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(clean);
    Ok(())
}

/// Loads the `mk_live_` PAT from `MICUP_PAT`, session memory, or the OS keyring.
pub fn load_pat() -> Result<Option<SecretToken>, CredentialError> {
    if let Ok(env_pat) = std::env::var("MICUP_PAT")
        && !env_pat.trim().is_empty()
    {
        if !env_pat.trim().starts_with("mk_live_") {
            return Err(CredentialError::InvalidPrefix);
        }
        return Ok(Some(SecretToken::new(env_pat.trim())));
    }

    if let Some(cached) = session_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return Ok(Some(cached));
    }

    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    match entry.get_password() {
        Ok(pw) if !pw.trim().is_empty() => {
            if !pw.trim().starts_with("mk_live_") {
                return Err(CredentialError::InvalidPrefix);
            }
            let tok = SecretToken::new(pw.trim());
            *session_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some(tok.clone());
            Ok(Some(tok))
        }
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(CredentialError::Keyring(e.to_string())),
    }
}

pub fn delete_pat() -> Result<(), CredentialError> {
    *session_cache().lock().unwrap_or_else(|e| e.into_inner()) = None;
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(CredentialError::Keyring(e.to_string())),
    }
}
