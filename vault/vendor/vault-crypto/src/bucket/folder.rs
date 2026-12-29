//! Rebuild one exact revision from a mutable working file. AES-SIV
//! (RFC 5297) is deterministic under the fresh random key of that revision.
//! Only the encrypted age envelope and a local clear digest need persisting.
use super::{
    Bucket, Identity, MAX_HEADER, ObjectKey, Record, digest, read_record, split, unpack, wrap,
};
use aes_siv::{KeyInit, siv::Aes256Siv};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

pub(super) const MAGIC: &[u8] = b"IOASEAL2";

// The string representation of the original age secret is unchanged.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Secret {
    Age(ObjectKey),
    Siv(SivKey),
    Stream { stream_key: SivKey },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SivKey {
    pub(super) aes256_siv: Vec<u8>,
}

impl Drop for SivKey {
    fn drop(&mut self) {
        self.aes256_siv.zeroize();
    }
}

impl SivKey {
    pub(super) fn cipher(&self) -> Result<Aes256Siv> {
        Aes256Siv::new_from_slice(&self.aes256_siv).map_err(|_| anyhow::anyhow!("invalid SIV key"))
    }

    fn encrypt(&self, id: &str, clear: &[u8]) -> Result<Vec<u8>> {
        self.cipher()?
            .encrypt([MAGIC, id.as_bytes()], clear)
            .map_err(|_| anyhow::anyhow!("folder encryption failed"))
    }
}

impl Record {
    pub(super) fn open(&self, body: &[u8]) -> Result<Vec<u8>> {
        match &self.secret {
            Secret::Age(secret) => secret.open(body, &self.hash, self.size),
            Secret::Stream { .. } => anyhow::bail!("expected a stream header"),
            Secret::Siv(secret) => {
                ensure!(
                    body.len().checked_sub(16) == Some(self.size) && digest(body) == self.hash,
                    "wrong sealed content"
                );
                secret
                    .cipher()?
                    .decrypt([MAGIC, self.bucket.as_bytes()], body)
                    .map_err(|_| anyhow::anyhow!("folder authentication failed"))
            }
        }
    }
}

/// Device-local metadata. The plaintext digest must stay off the wire.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderSeal {
    pub(super) envelope: Vec<u8>,
    pub(super) clear_hash: String,
    #[serde(default)]
    pub(super) streaming: bool,
}

impl Bucket {
    pub fn seal_folder(&self, clear: &[u8]) -> Result<(FolderSeal, Vec<u8>)> {
        let mut key = SivKey {
            aes256_siv: vec![0; 64],
        };
        getrandom::fill(&mut key.aes256_siv)
            .map_err(|_| anyhow::anyhow!("key generation failed"))?;
        let body = key.encrypt(&self.id, clear)?;
        let envelope = wrap(
            &self.recipient,
            &Record {
                bucket: self.id.clone(),
                hash: digest(&body),
                size: clear.len(),
                secret: Secret::Siv(key),
            },
        )?;
        let seal = FolderSeal {
            envelope,
            streaming: false,
            clear_hash: digest(clear),
        };
        let blob = seal.assemble(&body)?;
        Ok((seal, blob))
    }
}

impl FolderSeal {
    pub fn clear_hash(&self) -> &str {
        &self.clear_hash
    }

    fn assemble(&self, body: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            (1..=MAX_HEADER).contains(&self.envelope.len()),
            "invalid envelope"
        );
        let len = (self.envelope.len() as u32).to_be_bytes();
        Ok([MAGIC, &len, &self.envelope, body].concat())
    }

    pub fn open(id: &str, owner: &Identity, blob: &[u8]) -> Result<(Self, Vec<u8>)> {
        ensure!(blob.starts_with(MAGIC), "expected IOASEAL2 folder revision");
        let (record, body) = unpack(id, owner, blob)?;
        let clear = record.open(body)?;
        let (header, _) = split(blob)?;
        Ok((
            Self {
                envelope: header.to_vec(),
                streaming: false,
                clear_hash: digest(&clear),
            },
            clear,
        ))
    }

    pub fn reproduce(
        &self,
        id: &str,
        owner: &Identity,
        clear: &[u8],
        expected: &str,
    ) -> Result<Vec<u8>> {
        ensure!(digest(clear) == self.clear_hash, "working file changed");
        let record = read_record(id, owner, &self.envelope)?;
        let Secret::Siv(key) = record.secret else {
            anyhow::bail!("wrong folder key format")
        };
        let body = key.encrypt(id, clear)?;
        ensure!(
            record.size == clear.len() && record.hash == digest(&body),
            "wrong folder revision"
        );
        let blob = self.assemble(&body)?;
        ensure!(digest(&blob) == expected, "wrong reconstructed ciphertext");
        Ok(blob)
    }
}
