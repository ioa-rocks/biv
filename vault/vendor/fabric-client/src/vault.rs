//! Paged catalog access and bounded reads through the running Vault daemon.
use crate::{Client, http};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::timeout;

#[derive(Debug, Deserialize)]
pub struct VaultObject {
    pub id: String,
    pub name: String,
    pub blob: String,
    pub kind: String,
    pub size: u64,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ObjectPage {
    pub objects: Vec<VaultObject>,
    pub next: String,
}

fn check_id(value: &str, length: usize) -> Result<()> {
    ensure!(
        value.len() == length && value.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid Vault identifier"
    );
    Ok(())
}

/// A visible association is discovery metadata. Applications still
/// verify the payload and select a trusted producer before consuming it.
#[derive(Debug, Deserialize)]
pub struct Dataset {
    pub parent: String,
    pub class: String,
    pub schema: String,
    pub producer: String,
}

#[derive(Debug, Deserialize)]
pub struct Companion {
    pub dataset: Dataset,
    pub live_bytes: u64,
    #[serde(flatten)]
    pub bucket: crate::Bucket,
}

#[derive(Debug, Deserialize)]
pub struct Datasets {
    pub source: crate::Bucket,
    pub source_revision: String,
    pub datasets: Vec<Companion>,
}

#[derive(Debug, Deserialize)]
pub struct Change {
    pub deleted: bool,
    #[serde(flatten)]
    pub object: VaultObject,
}

#[derive(Debug, Deserialize)]
pub struct ChangePage {
    pub bucket: String,
    pub cursor: String,
    pub reset: bool,
    pub more: bool,
    pub objects: Vec<Change>,
}

fn check_cursor(cursor: &str) -> Result<()> {
    let Some((stream, n)) = cursor.split_once('.') else {
        anyhow::bail!("invalid change cursor")
    };
    check_id(stream, 64)?;
    ensure!(
        n.len() <= 19 && n.bytes().all(|c| c.is_ascii_digit()) && n.parse::<i64>().is_ok(),
        "invalid change cursor"
    );
    Ok(())
}

impl Client {
    /// Start with an empty cursor. Persist the returned cursor after
    /// applying the page, clearing the old projection first on reset.
    pub async fn changes(&self, bucket: &str, after: &str, wait: bool) -> Result<ChangePage> {
        check_id(bucket, 64)?;
        if !after.is_empty() {
            check_cursor(after)?;
        }
        let path = format!("/v0/buckets/{bucket}/changes?after={after}&wait={wait}");
        let page: ChangePage = timeout(
            Duration::from_secs(20),
            http::get(&self.0.join("store/vault"), &path),
        )
        .await??;
        check_cursor(&page.cursor)?;
        ensure!(
            page.bucket == bucket
                && (page.cursor != after || (page.objects.is_empty() && !page.more)),
            "invalid change page"
        );
        for change in &page.objects {
            check_id(&change.object.id, 32)?;
        }
        Ok(page)
    }

    pub async fn datasets(&self, bucket: &str) -> Result<Datasets> {
        check_id(bucket, 64)?;
        let path = format!("/v0/buckets/{bucket}/datasets");
        let result: Datasets = timeout(
            Duration::from_secs(10),
            http::get(&self.0.join("store/vault"), &path),
        )
        .await??;
        ensure!(result.source.id == bucket, "wrong dataset source");
        check_id(&result.source_revision, 64)?;
        for item in &result.datasets {
            check_id(&item.bucket.id, 64)?;
            ensure!(
                item.dataset.parent == bucket
                    && item.bucket.owner == result.source.owner
                    && item.bucket.id != bucket,
                "unrelated dataset"
            );
        }
        Ok(result)
    }

    /// Returns live objects in ID order. This is a moving catalog. Pin the
    /// chosen head when requesting bytes, even within one page.
    pub async fn objects(&self, bucket: &str, after: &str) -> Result<ObjectPage> {
        check_id(bucket, 64)?;
        if !after.is_empty() {
            check_id(after, 32)?;
        }
        let path = format!("/v0/buckets/{bucket}/objects/page?after={after}");
        let page: ObjectPage = timeout(
            Duration::from_secs(10),
            http::get(&self.0.join("store/vault"), &path),
        )
        .await??;
        if !page.next.is_empty() {
            check_id(&page.next, 32)?;
            ensure!(page.next.as_str() > after, "Vault cursor did not advance");
        }
        Ok(page)
    }

    /// The caller supplies a hard limit and verifies the returned bytes
    /// against the expected digest before consuming them.
    pub async fn object_bytes(
        &self,
        bucket: &str,
        object: &str,
        blob: &str,
        limit: usize,
    ) -> Result<Vec<u8>> {
        self.read_object(bucket, object, blob, limit, "content")
            .await
    }

    /// Fail if the current original isn't already present. An old server
    /// will reject this separate route instead of fetching by mistake.
    pub async fn local_object_bytes(
        &self,
        bucket: &str,
        object: &str,
        blob: &str,
        limit: usize,
    ) -> Result<Vec<u8>> {
        self.read_object(bucket, object, blob, limit, "content/local")
            .await
    }

    async fn read_object(
        &self,
        bucket: &str,
        object: &str,
        blob: &str,
        limit: usize,
        route: &str,
    ) -> Result<Vec<u8>> {
        check_id(bucket, 64)?;
        check_id(object, 32)?;
        check_id(blob, 64)?;
        let path = format!("/v0/buckets/{bucket}/{route}?ref={object}&blob={blob}");
        let bytes = timeout(
            Duration::from_secs(120),
            http::request(&self.0.join("store/vault"), &path, None, limit),
        )
        .await??;
        Ok(bytes.into())
    }
}
