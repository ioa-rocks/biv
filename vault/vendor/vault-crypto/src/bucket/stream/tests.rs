use super::*;
use crate::{Snapshot, digest};
use std::io::{self, Cursor};

fn sample(clear: &[u8]) -> Result<(String, Identity, SealedStream, Vec<u8>)> {
    let id = digest(b"photos");
    let owner = Identity::generate();
    let stream =
        Bucket::new(&id, owner.to_public())?.prepare_stream(clear.len() as u64, &digest(clear))?;
    let mut blob = Vec::new();
    let hash = stream.encode(clear, &mut blob)?;
    assert_eq!(hash, digest(&blob));
    assert_eq!(stream.blob_size(), blob.len() as u64);
    Ok((id, owner, stream, blob))
}

#[test]
fn empty_exact_and_ragged_files_round_trip() -> Result<()> {
    for size in [0, 1, FRAME_CLEAR, FRAME_CLEAR + 7] {
        let clear = vec![5; size];
        let (id, owner, stream, blob) = sample(&clear)?;
        assert_eq!(Bucket::open(&id, &owner, &blob)?, clear);
        let recipe = stream.seal()?;
        let mut regenerated = vec![];
        recipe
            .stream(&id, &owner)?
            .encode(&clear[..], &mut regenerated)?;
        assert_eq!(regenerated, blob);
        assert!(stream.frame_range(0..size as u64 + 1).is_err());
        assert!(Bucket::open(&id, &owner, &blob[..blob.len() - 1]).is_err());
        assert!(
            stream
                .encode(clear.as_slice().chain(&[1][..]), io::sink())
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn authenticate_each_requested_frame_before_output() -> Result<()> {
    let n = FRAME_CLEAR as u64;
    let mut clear = vec![42; 2 * FRAME_CLEAR];
    clear[FRAME_CLEAR] = 7;
    let (id, owner, stream, mut blob) = sample(&clear)?;
    let range = n - 1..n + 1;
    let frames = stream.frame_range(range.clone())?;
    let data = &mut blob[frames.start as usize..frames.end as usize];
    let mut result = vec![];
    assert_eq!(stream.decode(&data[..], &mut result, range)?, None);
    assert_eq!(result, [42, 7]);
    data.rotate_left(FRAME);
    let mut refused = vec![];
    assert!(stream.decode(&data[..], &mut refused, 0..1).is_err());
    assert!(refused.is_empty());
    data.rotate_right(FRAME);
    data[FRAME - 1] ^= 1;
    assert!(stream.decode(&data[..], &mut refused, 0..1).is_err());
    assert!(refused.is_empty());
    assert!(Bucket::open(&id, &owner, &blob).is_err());
    assert!(SealedStream::from_reader(&id, &Identity::generate(), &blob[..]).is_err());
    assert!(SealedStream::from_reader(&digest(b"other"), &owner, &blob[..]).is_err());
    blob[STREAM_HEADER - 1] = 1;
    assert!(SealedStream::from_reader(&id, &owner, &blob[..]).is_err());
    Ok(())
}

#[test]
fn snapshot_requires_the_reviewed_revision() -> Result<()> {
    let (id, owner, _, blob) = sample(b"selected")?;
    let guest = Identity::generate();
    let mut snap = Snapshot::new(&id)?;
    let hash = digest(&blob);
    assert!(
        snap.add_reader(&owner, &digest(b"wrong"), &blob[..])
            .is_err()
    );
    snap.add_reader(&owner, &hash, &blob[..])?;
    let wrapped = snap.encrypt(&guest.to_public())?;
    let open = || Snapshot::decrypt(&id, &guest, &wrapped);
    assert_eq!(open()?.open(&blob)?, b"selected");
    assert!(open()?.into_stream(&digest(b"other"), &blob[..]).is_err());
    let mut file = &blob[..];
    let stream = open()?.into_stream(&hash, &mut file)?;
    let mut part = vec![];
    stream.decode(file, &mut part, 2..6)?;
    assert_eq!(part, b"lect");
    Ok(())
}

// Fail the test if a tail seek reads any earlier plaintext or reads
// the last frame again for a second proof group.
struct Tail(Cursor<Vec<u8>>);
impl Seek for Tail {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.0.seek(p)
    }
}
impl Read for Tail {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert!(self.0.position() >= FRAME_CLEAR as u64);
        self.0.read(buf)
    }
}
#[test]
fn virtual_reads_seek_directly_and_cache_one_frame() -> Result<()> {
    let clear = vec![9; FRAME_CLEAR + 100];
    let (_, _, stream, blob) = sample(&clear)?;
    let mut reader = CipherReader::new(Tail(Cursor::new(clear)), stream);
    let mut tail = [0; 9];
    reader.read_at(reader.size() - 9, &mut tail)?;
    assert_eq!(tail, blob[blob.len() - 9..]);
    reader.input.0.get_mut().clear();
    reader.read_at(reader.size() - 13, &mut tail)?;
    assert_eq!(tail, blob[blob.len() - 13..blob.len() - 4]);
    assert!(reader.read_at(reader.size() - 1, &mut tail).is_err());
    Ok(())
}
