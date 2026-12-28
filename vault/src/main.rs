//! Read-only bridge. Only this optional executable links the Fabric client.
//! One-shot discovery exits immediately. A browsing session keeps the reviewed
//! revisions so no original is ever selected by a display name.
use anyhow::{Context, Result, ensure};
use gallery_core::local::{FolderItem, LocalVault, Revision};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::Path;

fn field(text: &str) -> String {
    text.replace(char::is_control, " ")
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let vault = LocalVault::new(args.next().context("Missing workspace")?.into());
    let mut out = io::stdout().lock();
    if args.next().as_deref() == Some("buckets".as_ref()) {
        for bucket in vault.buckets()? {
            writeln!(out, "{}\t{}", bucket.id, field(&bucket.name))?;
        }
        return Ok(());
    }
    let mut lines = io::stdin().lock().lines();
    let request = lines.next().context("Expected a folder")??;
    let (bucket, folder) = request
        .strip_prefix("list\t")
        .and_then(|s| s.split_once('\t'))
        .context("Invalid folder request")?;
    let mut revisions = HashMap::new();
    for item in vault.list(bucket, Path::new(folder))? {
        match item {
            FolderItem::Directory(name) => writeln!(out, "dir\t{name}")?,
            FolderItem::File {
                name,
                tags,
                revision,
            } => {
                let token = token(bucket, &revision)?;
                write!(out, "file\t{token}\t{name}")?;
                for tag in tags {
                    write!(out, "\t{}", field(&tag))?;
                }
                writeln!(out)?;
                revisions.insert(token, revision);
            }
        }
    }
    writeln!(out, "end")?;
    out.flush()?;

    for line in lines {
        let line = line?;
        let token = line.strip_prefix("read\t").context("Expected a read")?;
        let revision = revisions.get(token).context("Unknown revision")?;
        match vault.read(bucket, revision) {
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

fn token(bucket: &str, revision: &Revision) -> Result<String> {
    for (part, len) in [(bucket, 64), (&revision.id, 32), (&revision.blob, 64)] {
        ensure!(
            part.len() == len && part.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid Vault revision"
        );
    }
    Ok(format!("{bucket}/{}/{}", revision.id, revision.blob))
}
