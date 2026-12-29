//! Stream an original through independent guest-sized Vault objects. The
//! protected descriptor authenticates their order, sizes and complete digest.
use super::{Identity, ObjectKey, digest};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const CHUNK_SIZE: usize = 6 << 20;

/// Contains a private decryption key. Share only inside a protected envelope.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkedFile {
    size: u64,
    hash: String,
    parts: Vec<String>,
    secret: ObjectKey,
}

impl ChunkedFile {
    /// The sink may receive chunks before an error. Commit their references
    /// together with the returned descriptor, or roll back on failure.
    pub fn seal(
        mut source: impl Read,
        mut store: impl FnMut(&str, &[u8]) -> Result<()>,
    ) -> Result<Self> {
        let secret = Identity::generate();
        let recipient = secret.to_public();
        let mut hasher = blake3::Hasher::new();
        let mut parts = Vec::new();
        let mut size = 0;
        let mut buffer = zeroize::Zeroizing::new(Vec::new());
        loop {
            buffer.clear();
            let n = source
                .by_ref()
                .take(CHUNK_SIZE as u64)
                .read_to_end(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer);
            size += n as u64;
            let blob = age::encrypt(&recipient, &buffer)?;
            let hash = digest(&blob);
            store(&hash, &blob)?;
            parts.push(hash);
        }
        Ok(Self {
            size,
            hash: hasher.finalize().to_hex().to_string(),
            parts,
            secret: ObjectKey(secret),
        })
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.size.div_ceil(CHUNK_SIZE as u64) == self.parts.len() as u64,
            "invalid part count"
        );
        for hash in self.parts.iter().chain([&self.hash]) {
            ensure!(
                blake3::Hash::from_hex(hash)?.to_hex().as_str() == hash,
                "invalid file digest"
            );
        }
        Ok(())
    }

    /// Write to a private staging file. Publish only after the final check.
    pub fn open(
        &self,
        mut fetch: impl FnMut(&str) -> Result<Vec<u8>>,
        mut out: impl Write,
    ) -> Result<()> {
        self.validate()?;
        let mut remaining = self.size;
        let mut check = blake3::Hasher::new();
        for hash in &self.parts {
            let bytes = fetch(hash)?;
            let len = remaining.min(CHUNK_SIZE as u64) as usize;
            let clear = zeroize::Zeroizing::new(self.secret.open(&bytes, hash, len)?);
            check.update(&clear);
            out.write_all(&clear)?;
            remaining -= len as u64;
        }
        ensure!(
            check.finalize().to_hex().as_str() == self.hash,
            "wrong reconstructed digest"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn streaming_round_trip_and_wrong_part() -> Result<()> {
        let mut input = vec![17u8; CHUNK_SIZE + 1];
        input[CHUNK_SIZE] = 9;
        let mut stored = HashMap::new();
        let file = ChunkedFile::seal(&input[..], |hash, data| {
            assert!(data.len() < 8 << 20);
            stored.insert(hash.to_string(), data.to_vec());
            Ok(())
        })?;
        assert_eq!(stored.len(), 2);
        let mut out = vec![];
        file.open(|h| Ok(stored[h].clone()), &mut out)?;
        assert_eq!(out, input);
        assert!(
            file.open(|_| Ok(stored[&file.parts[1]].clone()), std::io::sink())
                .is_err()
        );
        Ok(())
    }
}
