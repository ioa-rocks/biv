//! A bucket recipient wraps each independent object key. A snapshot wraps
//! the selected keys for a different recipient without rewriting any blob.
mod folder;
mod stream;
use super::{Identity, ObjectKey, Recipient, digest};
use anyhow::{Context, Result, ensure};
pub use folder::FolderSeal;
use folder::Secret;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use stream::{CipherReader, FRAME_CLEAR, STREAM_HEADER, SealedStream};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"IOASEAL1";
const MAX_HEADER: usize = 16 << 10;
pub const MAX_SNAPSHOT: usize = 2 << 20;
pub const MAX_OBJECTS: usize = 256;

pub struct Bucket {
    id: String,
    recipient: Recipient,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    bucket: String,
    hash: String,
    size: usize,
    secret: Secret,
}

impl Bucket {
    /// Pin the full bucket ID and a locally chosen default wrapping key.
    pub fn new(id: &str, recipient: Recipient) -> Result<Self> {
        check_digest(id)?;
        Ok(Self {
            id: id.into(),
            recipient,
        })
    }

    /// The holder stores one opaque blob, including the wrapped owner key.
    pub fn seal(&self, clear: &[u8]) -> Result<Vec<u8>> {
        let (secret, ciphertext) = ObjectKey::seal(clear)?;
        let record = Record {
            bucket: self.id.clone(),
            hash: digest(&ciphertext),
            size: clear.len(),
            secret: Secret::Age(secret),
        };
        let header = wrap(&self.recipient, &record)?;
        ensure!(header.len() <= MAX_HEADER, "oversized key record");
        let mut blob = Vec::with_capacity(MAGIC.len() + 4 + header.len() + ciphertext.len());
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&(header.len() as u32).to_be_bytes());
        blob.extend_from_slice(&header);
        blob.extend_from_slice(&ciphertext);
        Ok(blob)
    }

    pub fn open(id: &str, owner: &Identity, blob: &[u8]) -> Result<Vec<u8>> {
        if SealedStream::matches(blob) {
            let stream = SealedStream::from_reader(id, owner, blob)?;
            let mut clear = Vec::new();
            stream.decode(&blob[STREAM_HEADER..], &mut clear, 0..stream.clear_size())?;
            return Ok(clear);
        }
        let (record, ciphertext) = unpack(id, owner, blob)?;
        record.open(ciphertext)
    }
}

fn check_digest(id: &str) -> Result<()> {
    ensure!(
        blake3::Hash::from_hex(id)?.to_hex().as_str() == id,
        "invalid digest"
    );
    Ok(())
}

fn wrap(recipient: &Recipient, value: &impl Serialize) -> Result<Vec<u8>> {
    let encoded = Zeroizing::new(serde_json::to_vec(value)?);
    Ok(age::encrypt(recipient, &encoded)?)
}

fn split(blob: &[u8]) -> Result<(&[u8], &[u8])> {
    let data = blob
        .strip_prefix(MAGIC)
        .or_else(|| blob.strip_prefix(folder::MAGIC))
        .context("expected a sealed Vault object")?;
    let (len, rest) = data
        .split_first_chunk::<4>()
        .context("missing header length")?;
    let len = u32::from_be_bytes(*len) as usize;
    ensure!(
        (1..=MAX_HEADER).contains(&len) && len < rest.len(),
        "bad key record length"
    );
    Ok(rest.split_at(len))
}

fn read_record(id: &str, owner: &Identity, header: &[u8]) -> Result<Record> {
    check_digest(id)?;
    let clear = Zeroizing::new(age::decrypt(owner, header)?);
    let record: Record =
        serde_json::from_slice(&clear).map_err(|_| anyhow::anyhow!("invalid key record"))?;
    ensure!(record.bucket == id, "wrong bucket");
    Ok(record)
}

fn unpack<'a>(id: &str, owner: &Identity, blob: &'a [u8]) -> Result<(Record, &'a [u8])> {
    let (header, ciphertext) = split(blob)?;
    let record = read_record(id, owner, header)?;
    ensure!(
        (matches!(record.secret, Secret::Age(_)) && blob.starts_with(MAGIC))
            || (matches!(record.secret, Secret::Siv(_)) && blob.starts_with(folder::MAGIC)),
        "wrong seal format"
    );
    Ok((record, ciphertext))
}

/// An explicit set of exact sealed revisions. No tag expression is evaluated
/// when a recipient opens a file. No bucket private key leaves the owner.
pub struct Snapshot {
    bucket: String,
    records: BTreeMap<String, Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    ioa_vault_snapshot_v1: BTreeMap<String, Record>,
}

impl Snapshot {
    pub fn new(bucket: &str) -> Result<Self> {
        check_digest(bucket)?;
        Ok(Self {
            bucket: bucket.into(),
            records: BTreeMap::new(),
        })
    }

    /// Verify the reviewed digest even if the head changed during download.
    pub fn add(&mut self, owner: &Identity, expected: &str, blob: &[u8]) -> Result<()> {
        if SealedStream::matches(blob) {
            return self.add_reader(owner, expected, blob);
        }
        ensure!(digest(blob) == expected, "revision changed since review");
        let (record, ciphertext) = unpack(&self.bucket, owner, blob)?;
        ensure!(record.hash == digest(ciphertext), "wrong ciphertext digest");
        ensure!(self.records.len() < MAX_OBJECTS, "snapshot too large");
        self.records.insert(expected.into(), record);
        Ok(())
    }

    pub fn encrypt(self, recipient: &Recipient) -> Result<Vec<u8>> {
        ensure!(!self.records.is_empty(), "empty snapshot");
        let data = wrap(
            recipient,
            &Manifest {
                ioa_vault_snapshot_v1: self.records,
            },
        )?;
        ensure!(data.len() <= MAX_SNAPSHOT, "snapshot too large");
        Ok(data)
    }

    /// A manifest is confidential. Authenticate its source separately.
    pub fn decrypt(bucket: &str, recipient: &Identity, bytes: &[u8]) -> Result<Self> {
        check_digest(bucket)?;
        ensure!(bytes.len() <= MAX_SNAPSHOT, "snapshot too large");
        let clear = Zeroizing::new(age::decrypt(recipient, bytes)?);
        let manifest: Manifest =
            serde_json::from_slice(&clear).map_err(|_| anyhow::anyhow!("invalid snapshot"))?;
        let records = manifest.ioa_vault_snapshot_v1;
        ensure!(
            (1..=MAX_OBJECTS).contains(&records.len()),
            "bad snapshot count"
        );
        for (hash, record) in &records {
            check_digest(hash)?;
            ensure!(record.bucket == bucket, "wrong bucket");
        }
        Ok(Self {
            bucket: bucket.into(),
            records,
        })
    }

    pub fn hashes(&self) -> impl Iterator<Item = &str> {
        self.records.keys().map(String::as_str)
    }

    pub fn open(&self, blob: &[u8]) -> Result<Vec<u8>> {
        let record = self
            .records
            .get(&digest(blob))
            .context("revision outside snapshot")?;
        if SealedStream::matches(blob) {
            return SealedStream::open_reviewed(record, blob);
        }
        let (_, ciphertext) = split(blob)?;
        record.open(ciphertext)
    }
}
