//! Read-only Vault bridge. Both the direct browser and optional indexer use
//! the same validation, revision pins and device permissions.
use anyhow::{Context, Result, ensure};
use fabric_client::{Client, VaultObject};
use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::{fs, os::unix::fs::MetadataExt};
use vault_crypto::{Bucket, Identity, digest};
use zeroize::Zeroizing;

fn field(text: &str) -> String {
    text.replace(char::is_control, " ")
}

fn valid_path(name: &str) -> bool {
    !name.chars().any(char::is_control) && name.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("biv-vault {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let client = Client::new(args.next().context("Missing workspace")?);
    let mut out = io::BufWriter::new(io::stdout().lock());
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("buckets") => {
            for b in client.buckets().await? {
                writeln!(out, "{}\t{}", b.id, field(&b.name))?;
            }
            return Ok(out.flush()?);
        }
        Some("fetch") => {
            let token = args.next().context("Missing token")?;
            let size = args
                .next()
                .context("Missing size")?
                .to_string_lossy()
                .parse()?;
            let bytes = read(&client, &token.to_string_lossy(), size, true).await?;
            out.write_all(&bytes)?;
            return Ok(out.flush()?);
        }
        None => {}
        _ => anyhow::bail!("Unknown command"),
    }
    let mut lines = io::stdin().lock().lines();
    let request = lines.next().context("Expected a folder")??;
    let mut parts = request.splitn(3, '\t');
    let recursive = match parts.next() {
        Some("catalog") => true,
        Some("list") => false,
        _ => anyhow::bail!("Invalid request"),
    };
    let bucket = parts.next().context("Missing bucket")?;
    let folder = parts.next().context("Missing folder")?;
    ensure!(folder.is_empty() || valid_path(folder), "Invalid folder");
    let mut revisions = HashMap::new();
    let mut folders = BTreeSet::new();
    let mut after = String::new();
    loop {
        let page = client.objects(bucket, &after).await?;
        for VaultObject {
            id,
            blob,
            kind,
            name,
            tags,
            size,
        } in page.objects
        {
            if !valid_path(&name) {
                continue;
            }
            let Ok(rest) = Path::new(&name).strip_prefix(folder) else {
                continue;
            };
            let Some(name) = rest.to_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if !recursive && (name.contains('/') || kind == "dir") {
                folders.insert(name.split('/').next().unwrap().to_owned());
                continue;
            }
            if kind != "file"
                || !matches!(
                    rest.extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str(),
                    "jpg" | "jpeg" | "png" | "webp"
                )
            {
                continue;
            }
            let token = format!("{bucket}/{id}/{blob}");
            check_token(&token)?;
            if recursive {
                write!(out, "file\t{token}\t{size}\t{name}")?;
            } else {
                write!(out, "file\t{token}\t{name}")?;
            }
            for tag in tags {
                write!(out, "\t{}", field(&tag))?
            }
            writeln!(out)?;
            revisions.insert(token, size);
        }
        if page.next.is_empty() {
            break;
        }
        after = page.next;
    }
    for name in folders {
        writeln!(out, "dir\t{name}")?
    }
    writeln!(out, "end")?;
    out.flush()?;
    for line in lines {
        let line = line?;
        // Recursive indexing is never allowed to trigger network downloads.
        let token = line.strip_prefix("read\t").context("Expected a read")?;
        let size = revisions.get(token).context("Unknown revision")?;
        match read(&client, token, *size, !recursive).await {
            Ok(bytes) => {
                writeln!(out, "{}", bytes.len())?;
                out.write_all(&bytes)?;
            }
            Err(error) => writeln!(out, "error\t{}", field(&error.to_string()))?,
        }
        out.flush()?;
    }
    Ok(())
}

fn check_token(token: &str) -> Result<(&str, &str, &str)> {
    let (bucket, rest) = token.split_once('/').context("Missing bucket")?;
    let (id, blob) = rest.split_once('/').context("Missing object")?;
    for (part, len) in [(bucket, 64), (id, 32), (blob, 64)] {
        ensure!(
            part.len() == len && part.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid Vault identifier"
        );
    }
    Ok((bucket, id, blob))
}

const MAX_BYTES: u64 = 128 << 20;

async fn read(client: &Client, token: &str, size: u64, fetch: bool) -> Result<Vec<u8>> {
    let (bucket, id, blob) = check_token(token)?;
    ensure!(
        (1..=MAX_BYTES + (1 << 20)).contains(&size),
        "Invalid image size"
    );
    let bytes = if fetch {
        client.object_bytes(bucket, id, blob, size as usize).await?
    } else {
        client
            .local_object_bytes(bucket, id, blob, size as usize)
            .await?
    };
    ensure!(
        bytes.len() as u64 == size && digest(&bytes) == blob,
        "Photo changed. Refresh with F5."
    );
    if !bytes.starts_with(b"IOASEAL") {
        return checked_image(bytes);
    }
    let path = client
        .workspace()
        .join("store/vault/folder-keys")
        .join(bucket);
    let meta = path
        .symlink_metadata()
        .context("This device needs the bucket key to open sealed photos")?;
    ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0 && meta.nlink() == 1 && meta.len() <= 8192,
        "Expected a private bucket key with one link"
    );
    let mut key = Zeroizing::new(String::new());
    fs::File::open(&path)?.take(8193).read_to_string(&mut key)?;
    ensure!(key.len() <= 8192, "Oversized bucket key");
    let identity: Identity = key
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid folder key"))?;
    let pin = fs::read_to_string(client.workspace().join("vault-recipients").join(bucket))
        .context("Missing public bucket pin on this device")?;
    ensure!(
        identity.to_public().to_string() == pin.trim(),
        "Bucket key does not match the local pin"
    );
    checked_image(Bucket::open(bucket, &identity, &bytes)?)
}
use image::{ImageDecoder, ImageReader, Limits};
use std::io::Seek;
fn decoder<'a>(input: impl std::io::BufRead + Seek + 'a) -> Result<impl ImageDecoder + 'a> {
    let mut reader = ImageReader::new(input).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20000);
    limits.max_image_height = Some(20000);
    limits.max_alloc = Some(384 << 20);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        u64::from(w) * u64::from(h) <= 70_000_000 && decoder.total_bytes() <= 300 << 20,
        "image exceeds decoding limit"
    );
    Ok(decoder)
}

fn checked_image(bytes: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Image exceeds the viewer limit"
    );
    decoder(std::io::Cursor::new(&bytes))?;
    Ok(bytes)
}
