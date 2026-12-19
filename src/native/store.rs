//! Process-only and encrypted local stores for native session credentials.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::ClientCoreError;

const CONTEXT: &[u8] = b"suyori-client-core/session/v1";
const NONCE_BYTES: usize = 12;

/// Storage for one account at one origin. Implementations must protect the
/// serialized credentials and replace them atomically during rotation.
pub trait SessionStore {
    /// Return no value only when signed out. Report storage errors separately.
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, ClientCoreError>;
    /// Persist new credentials before allowing authenticated requests.
    fn save(&mut self, record: &[u8]) -> Result<(), ClientCoreError>;
    /// Remove stored credentials. Clearing an empty store is a success.
    fn clear(&mut self) -> Result<(), ClientCoreError>;
}

/// In-memory credentials. Dropping the store clears its backing buffer.
#[derive(Default)]
pub struct MemoryStore(Option<Zeroizing<Vec<u8>>>);

impl SessionStore for MemoryStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, ClientCoreError> {
        Ok(self.0.clone())
    }

    fn save(&mut self, record: &[u8]) -> Result<(), ClientCoreError> {
        self.0 = Some(Zeroizing::new(record.to_vec()));
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClientCoreError> {
        self.0 = None;
        Ok(())
    }
}

/// AES-256-GCM session storage. Supply a dedicated random key retrieved from
/// the operating system's credential manager. Keep the file in private app data
/// and use a separate key for each account. The store never persists that key.
pub struct EncryptedFileStore {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl EncryptedFileStore {
    /// Use an existing private directory and a key supplied by the application.
    pub fn new(path: impl Into<PathBuf>, key: Zeroizing<[u8; 32]>) -> Self {
        Self {
            path: path.into(),
            key,
        }
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&*self.key).into())
    }
}

impl SessionStore for EncryptedFileStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, ClientCoreError> {
        let data = match fs::read(&self.path) {
            Ok(data) => data,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ClientCoreError::Storage),
        };
        let (nonce, ciphertext) = data
            .split_first_chunk::<NONCE_BYTES>()
            .ok_or(ClientCoreError::Storage)?;
        self.cipher()
            .decrypt(
                nonce.into(),
                Payload {
                    msg: ciphertext,
                    aad: CONTEXT,
                },
            )
            .map(|bytes| Some(Zeroizing::new(bytes)))
            .map_err(|_| ClientCoreError::Storage)
    }

    fn save(&mut self, record: &[u8]) -> Result<(), ClientCoreError> {
        let mut nonce = [0_u8; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| ClientCoreError::Storage)?;
        let ciphertext = self
            .cipher()
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: record,
                    aad: CONTEXT,
                },
            )
            .map_err(|_| ClientCoreError::Storage)?;
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let mut tmp = NamedTempFile::new_in(dir).map_err(|_| ClientCoreError::Storage)?;
        tmp.write_all(&nonce)
            .and_then(|_| tmp.write_all(&ciphertext))
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|_| ClientCoreError::Storage)?;
        tmp.persist(&self.path)
            .map_err(|_| ClientCoreError::Storage)?;
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClientCoreError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(_) => Err(ClientCoreError::Storage),
        }
    }
}
