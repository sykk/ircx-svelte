//! Password storage. Passwords go to the OS keyring (Secret Service on Linux,
//! Keychain on macOS, Credential Manager on Windows) and never into the database.

use std::collections::HashMap;
use std::sync::Mutex;

/// Where passwords are kept. Calls may block, so the core runs them off the
/// async runtime.
pub trait Secrets: Send + Sync + 'static {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// Keeps passwords in memory only. For tests, and as a fallback.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl Secrets for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// The OS keyring, falling back to memory (for this session only) when the
/// keyring is unavailable. `set` still returns the keyring error so the user
/// can be told the password won't be remembered.
pub struct KeyringSecrets {
    service: String,
    fallback: MemorySecrets,
}

impl KeyringSecrets {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            fallback: MemorySecrets::default(),
        }
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, key).map_err(|e| e.to_string())
    }
}

impl Secrets for KeyringSecrets {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        if let Some(v) = self.fallback.get(key)? {
            return Ok(Some(v));
        }
        match self.entry(key)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        match self
            .entry(key)
            .and_then(|e| e.set_password(value).map_err(|e| e.to_string()))
        {
            Ok(()) => {
                self.fallback.delete(key)?;
                Ok(())
            }
            Err(e) => {
                self.fallback.set(key, value)?;
                Err(e)
            }
        }
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.fallback.delete(key)?;
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

pub(crate) fn sasl_key(network: crate::NetworkId) -> String {
    format!("network-{}-sasl", network.0)
}

pub(crate) fn server_key(network: crate::NetworkId) -> String {
    format!("network-{}-server", network.0)
}
