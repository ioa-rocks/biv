use super::*;

#[test]
fn detached_keys_preserve_existing_age_descriptors() -> Result<()> {
    let clear = b"test file";
    let legacy = Identity::generate();
    let blob = age::encrypt(&legacy.to_public(), clear)?;
    let json = serde_json::to_string(legacy.to_string().expose_secret())?;
    let secret: ObjectKey = serde_json::from_str(&json)?;
    assert_eq!(secret.open(&blob, &digest(&blob), clear.len())?, clear);
    assert!(secret.open(&blob, &digest(&blob), 0).is_err());
    let (other, bytes) = ObjectKey::seal(clear)?;
    assert_ne!(digest(&blob), digest(&bytes));
    assert!(other.open(&blob, &digest(&blob), clear.len()).is_err());
    let encoded: String = serde_json::from_slice(&serde_json::to_vec(&other)?)?;
    let old_reader: Identity = encoded.parse().unwrap();
    assert_eq!(age::decrypt(&old_reader, &bytes)?, clear);
    Ok(())
}

#[test]
fn two_overlapping_shares_reuse_one_blob_and_exclude_every_other_revision() -> Result<()> {
    let id = digest(b"photos");
    let owner = Identity::generate();
    let store = Bucket::new(&id, owner.to_public())?;
    let beach = store.seal(b"beach")?;
    let trip = store.seal(b"train")?;
    let family = store.seal(b"family")?;
    let replacement = store.seal(b"beach")?;
    assert_ne!(beach, replacement);
    let alice = Identity::generate();
    let bob = Identity::generate();
    for (guest, other, selected, excluded) in [
        (&alice, &bob, &trip, &family),
        (&bob, &alice, &family, &trip),
    ] {
        let mut snapshot = Snapshot::new(&id)?;
        for blob in [&beach, selected] {
            snapshot.add(&owner, &digest(blob), blob)?;
        }
        let mut wrapped = snapshot.encrypt(&guest.to_public())?;
        let keys = Snapshot::decrypt(&id, guest, &wrapped)?;
        assert_eq!(keys.open(&beach)?, b"beach");
        assert_eq!(keys.open(selected)?, Bucket::open(&id, &owner, selected)?);
        assert!(keys.open(excluded).is_err());
        assert!(keys.open(&replacement).is_err());
        assert!(Bucket::open(&id, guest, excluded).is_err());
        assert!(Snapshot::decrypt(&id, other, &wrapped).is_err());
        assert!(Snapshot::decrypt(&digest(b"other"), guest, &wrapped).is_err());
        *wrapped.last_mut().unwrap() ^= 1;
        assert!(Snapshot::decrypt(&id, guest, &wrapped).is_err());
    }
    Ok(())
}

#[test]
fn damaged_or_misdirected_objects_never_enter_a_snapshot() -> Result<()> {
    let id = digest(b"photos");
    let owner = Identity::generate();
    let mut blob = Bucket::new(&id, owner.to_public())?.seal(b"")?;
    let hash = digest(&blob);
    let mut keys = Snapshot::new(&id)?;
    assert!(keys.add(&owner, &digest(b"old"), &blob).is_err());
    assert!(keys.add(&Identity::generate(), &hash, &blob).is_err());
    assert!(Bucket::open(&digest(b"other"), &owner, &blob).is_err());
    for len in [0, 8, 11, 12, blob.len() - 1] {
        assert!(Bucket::open(&id, &owner, &blob[..len]).is_err());
    }
    *blob.last_mut().unwrap() ^= 1;
    assert!(keys.add(&owner, &digest(&blob), &blob).is_err());
    assert!(Bucket::open(&id, &owner, &blob).is_err());
    assert!(keys.encrypt(&owner.to_public()).is_err());
    Ok(())
}

#[test]
fn folder_retries_are_exact_and_private_to_the_revision() -> Result<()> {
    let id = digest(b"photos");
    let owner = Identity::generate();
    let guest = Identity::generate();
    let bucket = Bucket::new(&id, owner.to_public())?;
    for clear in [&b""[..], b"small", &[91; 8193]] {
        let (seal, blob) = bucket.seal_folder(clear)?;
        let hash = digest(&blob);
        let persisted = serde_json::to_vec(&seal)?;
        let restored: FolderSeal = serde_json::from_slice(&persisted)?;
        assert_eq!(restored.reproduce(&id, &owner, clear, &hash)?, blob);
        let (received, bytes) = FolderSeal::open(&id, &owner, &blob)?;
        assert_eq!(bytes, clear);
        assert_eq!(received.reproduce(&id, &owner, clear, &hash)?, blob);
        assert_eq!(Bucket::open(&id, &owner, &blob)?, clear);
        assert!(restored.reproduce(&id, &guest, clear, &hash).is_err());
        assert!(restored.reproduce(&id, &owner, b"edited", &hash).is_err());
        assert!(restored.reproduce(&id, &owner, clear, &id).is_err());
        assert!(FolderSeal::open(&digest(b"elsewhere"), &owner, &blob).is_err());
        assert!(FolderSeal::open(&id, &owner, clear).is_err());
        assert!(FolderSeal::open(&id, &owner, &bucket.seal(clear)?).is_err());
        let (_, other) = bucket.seal_folder(clear)?;
        assert_ne!(blob, other);
        let mut keys = Snapshot::new(&id)?;
        keys.add(&owner, &hash, &blob)?;
        let snapshot = Snapshot::decrypt(&id, &guest, &keys.encrypt(&guest.to_public())?)?;
        assert_eq!(snapshot.open(&blob)?, clear);
        assert!(snapshot.open(&other).is_err());
        for index in [7, 10, 14, blob.len() - 1] {
            let mut bad = blob.clone();
            bad[index] ^= 1;
            assert!(Bucket::open(&id, &owner, &bad).is_err());
        }
    }
    Ok(())
}
