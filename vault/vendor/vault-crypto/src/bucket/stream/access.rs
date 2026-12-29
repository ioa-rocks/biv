//! Preserve exact-revision snapshots while moving large files through
//! bounded buffers. Legacy formats retain their original size limit.
use super::{MAGIC, STREAM_HEADER, SealedStream, envelope};
use crate::{Identity, MAX_OBJECTS, Snapshot};
use anyhow::{Context, Result, ensure};
use std::io::{self, Read};

impl SealedStream {
    pub fn matches(prefix: &[u8]) -> bool {
        prefix.starts_with(MAGIC)
    }
}

impl Snapshot {
    pub fn add_reader(
        &mut self,
        owner: &Identity,
        expected: &str,
        mut input: impl Read,
    ) -> Result<()> {
        let mut prefix = Vec::new();
        input.by_ref().take(8).read_to_end(&mut prefix)?;
        let mut all = prefix.as_slice().chain(input);
        if !SealedStream::matches(&prefix) {
            const LEGACY_LIMIT: u64 = (16 << 20) + (64 << 10);
            let mut bytes = Vec::new();
            all.take(LEGACY_LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= LEGACY_LIMIT,
                "oversized legacy object"
            );
            return self.add(owner, expected, &bytes);
        }
        ensure!(self.records.len() < MAX_OBJECTS, "snapshot too large");
        let stream = SealedStream::from_reader(&self.bucket, owner, &mut all)?;
        let hash = stream.decode(all, io::sink(), 0..stream.clear_size())?;
        ensure!(
            hash.as_deref() == Some(expected),
            "revision changed since review"
        );
        self.records.insert(expected.into(), stream.record);
        Ok(())
    }

    /// Bind a stream to the exact reviewed digest. For range reads the
    /// caller must pin transport requests to this digest across windows.
    pub fn into_stream(mut self, expected: &str, mut input: impl Read) -> Result<SealedStream> {
        let record = self
            .records
            .remove(expected)
            .context("revision outside snapshot")?;
        let mut bytes = vec![0; STREAM_HEADER];
        input.read_exact(&mut bytes)?;
        envelope(&bytes)?;
        SealedStream::new(bytes, record)
    }
}
