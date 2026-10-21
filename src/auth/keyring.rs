//! The `keyring` credential backend: the OS credential store (Secret Service on Linux, Keychain on
//! macOS), service `gled`, account `<host>`.

use super::AuthError;
use crate::secret::Secret;

const SERVICE: &str = "gled";

fn entry(host: &str) -> Result<keyring::Entry, AuthError> {
    keyring::Entry::new(SERVICE, host).map_err(|e| AuthError::Keyring(e.to_string()))
}

/// Whether an OS keyring is usable here (headless Linux usually has none).
pub fn available() -> Result<(), String> {
    match keyring::Entry::store_status() {
        Ok(()) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn get(host: &str) -> Result<Option<Secret>, AuthError> {
    match entry(host)?.get_password() {
        Ok(t) => Ok(Some(Secret::new(t))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(AuthError::Keyring(e.to_string())),
    }
}

pub fn set(host: &str, token: &Secret) -> Result<(), AuthError> {
    entry(host)?
        .set_password(token.expose())
        .map_err(|e| AuthError::Keyring(e.to_string()))
}

pub fn delete(host: &str) -> Result<bool, AuthError> {
    match entry(host)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(AuthError::Keyring(e.to_string())),
    }
}
