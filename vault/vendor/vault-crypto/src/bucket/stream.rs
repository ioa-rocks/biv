//! IOASEAL3. A fixed header and fixed-stride authenticated frames make
//! encrypted offsets computable without a per-file table. The last frame
//! may be short. Even an empty file has one tag.
mod access;
#[cfg(test)]
mod tests;
use super::{
    Bucket, FolderSeal, Identity, Record, check_digest,
    folder::{Secret, SivKey},
    read_record, wrap,
};
use anyhow::{Result, ensure};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"IOASEAL3";
pub const STREAM_HEADER: usize = 16 * 1024;
const FRAME: usize = 256 * 1024;
const TAG: usize = 16;
pub const FRAME_CLEAR: usize = FRAME - TAG;

pub struct SealedStream {
    header: Vec<u8>,
    binding: blake3::Hash,
    record: Record,
    size: u64,
}

fn header(envelope: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        (1..=STREAM_HEADER - 12).contains(&envelope.len()),
        "invalid stream envelope"
    );
    let mut bytes = vec![0; STREAM_HEADER];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..12].copy_from_slice(&(envelope.len() as u32).to_be_bytes());
    bytes[12..12 + envelope.len()].copy_from_slice(envelope);
    Ok(bytes)
}

fn envelope(bytes: &[u8]) -> Result<&[u8]> {
    ensure!(
        bytes.len() == STREAM_HEADER && bytes.starts_with(MAGIC),
        "expected IOASEAL3 header"
    );
    let len = u32::from_be_bytes(bytes[8..12].try_into()?) as usize;
    ensure!(
        (1..=STREAM_HEADER - 12).contains(&len) && bytes[12 + len..].iter().all(|b| *b == 0),
        "bad stream header"
    );
    Ok(&bytes[12..12 + len])
}

impl Bucket {
    /// The digest and size come from a first pass over the source.
    pub fn prepare_stream(&self, size: u64, clear_hash: &str) -> Result<SealedStream> {
        check_digest(clear_hash)?;
        let mut stream_key = SivKey {
            aes256_siv: vec![0; 64],
        };
        getrandom::fill(&mut stream_key.aes256_siv)
            .map_err(|_| anyhow::anyhow!("key generation failed"))?;
        let record = Record {
            bucket: self.id.clone(),
            hash: clear_hash.into(),
            size: usize::try_from(size)?,
            secret: Secret::Stream { stream_key },
        };
        let bytes = header(&wrap(&self.recipient, &record)?)?;
        SealedStream::new(bytes, record)
    }
}

impl FolderSeal {
    pub fn streaming(&self) -> bool {
        self.streaming
    }
    pub fn stream(&self, id: &str, owner: &Identity) -> Result<SealedStream> {
        ensure!(self.streaming, "expected streaming seal");
        let stream = SealedStream::from_header(id, owner, &header(&self.envelope)?)?;
        ensure!(
            stream.record.hash == self.clear_hash,
            "wrong working digest"
        );
        Ok(stream)
    }
}

impl SealedStream {
    pub(super) fn open_reviewed(record: &Record, blob: &[u8]) -> Result<Vec<u8>> {
        let bytes = blob
            .get(..STREAM_HEADER)
            .ok_or_else(|| anyhow::anyhow!("short stream header"))?;
        envelope(bytes)?;
        let Secret::Stream { stream_key } = &record.secret else {
            anyhow::bail!("wrong stream key type")
        };
        let copy = Record {
            bucket: record.bucket.clone(),
            hash: record.hash.clone(),
            size: record.size,
            secret: Secret::Stream {
                stream_key: SivKey {
                    aes256_siv: stream_key.aes256_siv.clone(),
                },
            },
        };
        let stream = Self::new(bytes.to_vec(), copy)?;
        let mut out = Vec::new();
        stream.decode(&blob[STREAM_HEADER..], &mut out, 0..stream.clear_size())?;
        Ok(out)
    }

    fn new(header: Vec<u8>, record: Record) -> Result<Self> {
        ensure!(
            matches!(record.secret, Secret::Stream { .. }),
            "wrong stream key type"
        );
        check_digest(&record.hash)?;
        let n = record.size as u64;
        let overhead = n.div_ceil(FRAME_CLEAR as u64).max(1) * TAG as u64 + STREAM_HEADER as u64;
        ensure!(n <= i64::MAX as u64 - overhead, "sealed file too large");
        Ok(Self {
            binding: blake3::hash(&header),
            header,
            record,
            size: n + overhead,
        })
    }

    pub fn from_header(id: &str, owner: &Identity, bytes: &[u8]) -> Result<Self> {
        let record = read_record(id, owner, envelope(bytes)?)?;
        Self::new(bytes.to_vec(), record)
    }

    pub fn from_reader(id: &str, owner: &Identity, mut reader: impl Read) -> Result<Self> {
        let mut bytes = vec![0; STREAM_HEADER];
        reader.read_exact(&mut bytes)?;
        Self::from_header(id, owner, &bytes)
    }

    pub fn seal(&self) -> Result<FolderSeal> {
        Ok(FolderSeal {
            streaming: true,
            envelope: envelope(&self.header)?.to_vec(),
            clear_hash: self.record.hash.clone(),
        })
    }

    pub fn blob_size(&self) -> u64 {
        self.size
    }
    pub fn clear_size(&self) -> u64 {
        self.record.size as u64
    }
    pub fn clear_hash(&self) -> &str {
        &self.record.hash
    }

    fn key(&self) -> &SivKey {
        let Secret::Stream { stream_key } = &self.record.secret else {
            unreachable!("validated in new")
        };
        stream_key
    }

    fn frame_count(&self) -> u64 {
        self.clear_size().div_ceil(FRAME_CLEAR as u64).max(1)
    }

    fn frame_size(&self, index: u64) -> usize {
        (self.clear_size() - index * FRAME_CLEAR as u64).min(FRAME_CLEAR as u64) as usize
    }

    fn encrypt(&self, index: u64, clear: &[u8]) -> Result<Vec<u8>> {
        self.key()
            .cipher()?
            .encrypt(
                [MAGIC, self.binding.as_bytes(), &index.to_be_bytes()],
                clear,
            )
            .map_err(|_| anyhow::anyhow!("frame encryption failed"))
    }

    /// Write to a private sink and publish only after the digest checks.
    pub fn encode(&self, mut input: impl Read, mut output: impl Write) -> Result<String> {
        let mut plain = blake3::Hasher::new();
        let mut outer = blake3::Hasher::new();
        outer.update(&self.header);
        output.write_all(&self.header)?;
        let mut buf = Zeroizing::new(vec![0; FRAME_CLEAR]);
        for index in 0..self.frame_count() {
            let part = &mut buf[..self.frame_size(index)];
            input.read_exact(part)?;
            plain.update(part);
            let frame = self.encrypt(index, part)?;
            outer.update(&frame);
            output.write_all(&frame)?;
        }
        ensure!(
            input.read(&mut [0])? == 0 && plain.finalize().to_hex().as_str() == self.record.hash,
            "source changed while sealing"
        );
        Ok(outer.finalize().to_hex().to_string())
    }

    /// Map a half-open clear range to the complete ciphertext frames it needs.
    pub fn frame_range(&self, clear: Range<u64>) -> Result<Range<u64>> {
        ensure!(
            clear.start <= clear.end && clear.end <= self.clear_size(),
            "invalid plaintext range"
        );
        ensure!(
            !clear.is_empty() || self.clear_size() == 0,
            "empty plaintext range"
        );
        let start = clear.start / FRAME_CLEAR as u64;
        let end = clear.end.div_ceil(FRAME_CLEAR as u64).max(1);
        let offset = |i: u64| (STREAM_HEADER as u64 + i * FRAME as u64).min(self.size);
        Ok(offset(start)..offset(end))
    }

    /// Input starts at frame_range(clear).start. Authenticate entire frames,
    /// then emit only the requested plaintext. A full read checks both digests.
    pub fn decode(
        &self,
        mut input: impl Read,
        mut output: impl Write,
        clear: Range<u64>,
    ) -> Result<Option<String>> {
        let frames = self.frame_range(clear.clone())?;
        let full = clear == (0..self.clear_size());
        let mut plain = blake3::Hasher::new();
        let mut outer = blake3::Hasher::new();
        outer.update(&self.header);
        let mut frame = vec![0; FRAME];
        let first = clear.start / FRAME_CLEAR as u64;
        for index in first..first + (frames.end - frames.start).div_ceil(FRAME as u64) {
            let part = &mut frame[..self.frame_size(index) + TAG];
            input.read_exact(part)?;
            if full {
                outer.update(part);
            }
            let bytes = Zeroizing::new(
                self.key()
                    .cipher()?
                    .decrypt([MAGIC, self.binding.as_bytes(), &index.to_be_bytes()], part)
                    .map_err(|_| anyhow::anyhow!("frame {index} authentication failed"))?,
            );
            if full {
                plain.update(&bytes);
            }
            let base = index * FRAME_CLEAR as u64;
            let start = clear.start.saturating_sub(base) as usize;
            let end = (clear.end - base).min(bytes.len() as u64) as usize;
            output.write_all(&bytes[start..end])?;
        }
        if full {
            ensure!(
                input.read(&mut [0])? == 0
                    && plain.finalize().to_hex().as_str() == self.record.hash,
                "wrong stream digest or length"
            );
            return Ok(Some(outer.finalize().to_hex().to_string()));
        }
        Ok(None)
    }
}

/// A virtual encrypted file. A Bao window may visit many proof groups
/// within one frame. Encrypt that frame once and retain only it.
pub struct CipherReader<R> {
    input: R,
    stream: SealedStream,
    cached: Option<(u64, Vec<u8>)>,
}

impl<R: Read + Seek> CipherReader<R> {
    pub fn new(input: R, stream: SealedStream) -> Self {
        Self {
            input,
            stream,
            cached: None,
        }
    }
    pub fn size(&self) -> u64 {
        self.stream.size
    }
    /// Callers serving mutable files must verify against the stored outer
    /// digest or a proof rooted in it before releasing any bytes.
    pub fn read_at(&mut self, mut offset: u64, mut out: &mut [u8]) -> Result<()> {
        ensure!(
            offset <= self.size() && out.len() as u64 <= self.size() - offset,
            "range beyond ciphertext"
        );
        while !out.is_empty() {
            let data = if offset < STREAM_HEADER as u64 {
                &self.stream.header[offset as usize..]
            } else {
                let pos = offset - STREAM_HEADER as u64;
                let i = pos / FRAME as u64;
                if self.cached.as_ref().is_none_or(|(index, _)| *index != i) {
                    self.input.seek(SeekFrom::Start(i * FRAME_CLEAR as u64))?;
                    let mut buf = Zeroizing::new(vec![0; self.stream.frame_size(i)]);
                    self.input.read_exact(&mut buf)?;
                    self.cached = Some((i, self.stream.encrypt(i, &buf)?));
                }
                &self.cached.as_ref().unwrap().1[(pos % FRAME as u64) as usize..]
            };
            let n = out.len().min(data.len());
            out[..n].copy_from_slice(&data[..n]);
            out = &mut out[n..];
            offset += n as u64;
        }
        Ok(())
    }
}
