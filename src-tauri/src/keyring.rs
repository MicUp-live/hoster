use hoster_core::client::SecretToken;
use thiserror::Error;

const KEYRING_SERVICE: &str = "live.micup.hoster";
const KEYRING_ACCOUNT: &str = "micup_live_pat";

#[derive(Debug, Error)]
pub enum CredentialError {
    #[error("OS keyring error: {0}")]
    Keyring(String),
    #[error("PAT must start with mk_live_")]
    InvalidPrefix,
}

/// Saves a `mk_live_` Personal Access Token in the OS credential store (HC06).
/// Never writes tokens to SQLite, config files, or logs.
pub fn save_pat(token: &SecretToken) -> Result<(), CredentialError> {
    let raw = token.expose();
    if !raw.starts_with("mk_live_") {
        return Err(CredentialError::InvalidPrefix);
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    entry
        .set_password(raw)
        .map_err(|e| CredentialError::Keyring(e.to_string()))
}

/// Loads the `mk_live_` PAT from the OS keyring, falling back to `MICUP_PAT` env var
/// for headless CI/dev sessions.
pub fn load_pat() -> Result<Option<SecretToken>, CredentialError> {
    if let Ok(env_pat) = std::env::var("MICUP_PAT")
        && !env_pat.trim().is_empty()
    {
        if !env_pat.trim().starts_with("mk_live_") {
            return Err(CredentialError::InvalidPrefix);
        }
        return Ok(Some(SecretToken::new(env_pat)));
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    match entry.get_password() {
        Ok(pw) if !pw.trim().is_empty() => {
            if !pw.trim().starts_with("mk_live_") {
                return Err(CredentialError::InvalidPrefix);
            }
            Ok(Some(SecretToken::new(pw)))
        }
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(CredentialError::Keyring(err.to_string())),
    }
}

pub fn delete_pat() -> Result<(), CredentialError> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| CredentialError::Keyring(e.to_string()))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(CredentialError::Keyring(err.to_string())),
    }
}
