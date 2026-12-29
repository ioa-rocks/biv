//! Client-side encryption for immutable Vault revisions. No daemon, filesystem,
//! transport, grant or application dependencies. Serialization of ObjectKey
//! exports a secret. Only do it inside a protected message or key store.
mod bucket;
mod chunked;
pub use age::pq::{Identity, Recipient};
use age::secrecy::ExposeSecret;
use anyhow::{Result, ensure};
pub use bucket::{
    Bucket, CipherReader, FRAME_CLEAR, FolderSeal, MAX_OBJECTS, MAX_SNAPSHOT, STREAM_HEADER,
    SealedStream, Snapshot,
};
pub use chunked::{CHUNK_SIZE, ChunkedFile};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

/// One fresh age identity per revision. Keep the age string representation
/// compatible with Messenger's existing ioa.file.v1 descriptors and outbox.
pub struct ObjectKey(Identity);

impl ObjectKey {
    pub fn seal(clear: &[u8]) -> Result<(Self, Vec<u8>)> {
        let key = Identity::generate();
        let encrypted = age::encrypt(&key.to_public(), clear)?;
        Ok((Self(key), encrypted))
    }

    /// Bind the supplied bytes to the descriptor from the protected message.
    pub fn open(&self, encrypted: &[u8], hash: &str, size: usize) -> Result<Vec<u8>> {
        ensure!(digest(encrypted) == hash, "wrong ciphertext digest");
        let clear = age::decrypt(&self.0, encrypted)?;
        ensure!(clear.len() == size, "wrong plaintext length");
        Ok(clear)
    }
}

impl Serialize for ObjectKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.to_string().expose_secret())
    }
}

impl<'de> Deserialize<'de> for ObjectKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = Zeroizing::new(String::deserialize(deserializer)?);
        encoded
            .parse()
            .map(Self)
            .map_err(|_| serde::de::Error::custom("invalid object key"))
    }
}

pub fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[cfg(test)]
mod tests;
