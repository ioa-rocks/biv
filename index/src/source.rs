//! An inventory is complete or an error. A disconnected source is never an
//! empty replacement for the last successful scan.
use super::{Root, photo};
use anyhow::{Context, Result, ensure};
use revision_index::{Job, Key};
use std::{
    collections::HashSet,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};

const MAX: u64 = 512 << 20;

pub struct Item {
    pub key: Key,
    pub path: String,
    pub tags: String,
    pub size: u64,
    pub mtime: Option<i64>,
}

impl Item {
    pub fn job(&self) -> Job {
        Job {
            key: self.key.clone(),
            size: self.size,
        }
    }
}

fn stamp(m: &fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}

pub fn identity(dir: &Path) -> Result<String> {
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && dir.canonicalize()? == dir,
        "Folder moved or replaced"
    );
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

fn valid(s: &str) -> bool {
    !s.chars().any(char::is_control) && s.split('/').all(|c| !matches!(c, "" | "." | ".."))
}

fn local(root: &Root) -> Result<Vec<Item>> {
    let base = Path::new(&root.path);
    ensure!(
        identity(base)? == root.identity,
        "Folder unavailable or replaced"
    );
    let device = base.metadata()?.dev();
    let mut seen = HashSet::new();
    let mut dirs = vec![base.to_owned()];
    let mut items = Vec::new();
    while let Some(dir) = dirs.pop() {
        ensure!(
            dir.canonicalize()? == dir,
            "Directory changed while scanning"
        );
        let meta = dir.symlink_metadata()?;
        // Do not descend into other filesystems or cycle through bind mounts.
        if meta.dev() != device || !seen.insert(meta.ino()) {
            continue;
        }
        for entry in dir.read_dir()? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') || name.chars().any(char::is_control) {
                continue;
            }
            if kind.is_dir() {
                if root.recursive {
                    dirs.push(path);
                }
                continue;
            }
            if !kind.is_file() || !photo::supported(&path) {
                continue;
            }
            let m = entry.metadata()?;
            let path = path
                .strip_prefix(base)?
                .to_str()
                .context("Invalid path")?
                .to_owned();
            items.push(Item {
                key: Key {
                    object: path.clone(),
                    revision: stamp(&m),
                },
                path,
                tags: String::new(),
                size: m.len(),
                mtime: Some(m.mtime()),
            });
        }
    }
    ensure!(
        identity(base)? == root.identity,
        "Folder changed during scan"
    );
    Ok(items)
}

pub fn original(root: &Root, key: &Key) -> Result<Vec<u8>> {
    if root.vault() {
        let mut args = key.revision.split('/');
        let blob = args.next().context("Missing revision")?;
        let size = args.next().context("Missing size")?;
        let token = format!("{}/{}/{blob}", root.bucket, key.object);
        let out = command(root)?.args(["fetch", &token, size]).output()?;
        ensure!(
            out.status.success(),
            "Vault original unavailable or changed. Rescan the collection."
        );
        return Ok(out.stdout);
    }
    ensure!(valid(&key.object), "Invalid path");
    let base = Path::new(&root.path);
    let path = base.join(&key.object);
    ensure!(
        identity(base).as_ref().ok() == Some(&root.identity)
            && path.canonicalize().ok().as_ref() == Some(&path),
        "Original unavailable. Reconnect the source or rescan the collection."
    );
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let m = file.metadata()?;
    ensure!(
        m.is_file() && stamp(&m) == key.revision,
        "Photo changed. Rescan the collection."
    );
    ensure!(m.len() <= MAX, "Image exceeds 512 MiB collection limit");
    let mut bytes = Vec::with_capacity(m.len() as usize);
    (&mut file).take(MAX + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == m.len()
            && stamp(&file.metadata()?) == key.revision
            && stamp(&path.symlink_metadata()?) == key.revision,
        "Photo changed while reading"
    );
    Ok(bytes)
}

pub fn workspace() -> Result<PathBuf> {
    let path = env::var_os("BIV_FABRIC_STATE")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/fabric-rs")))
        .context("No Fabric workspace")?;
    Ok(path.canonicalize()?)
}

fn command(root: &Root) -> Result<Command> {
    let state = workspace()?;
    ensure!(
        state == Path::new(&root.identity),
        "Different Fabric workspace"
    );
    let mut cmd = Command::new(
        env::var_os("BIV_VAULT_HELPER")
            .map(PathBuf::from)
            .unwrap_or(env::current_exe()?.with_file_name("biv-vault")),
    );
    cmd.arg(state).stderr(Stdio::null());
    Ok(cmd)
}

pub struct Catalog {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn inventory(root: &Root) -> Result<(Vec<Item>, Option<Catalog>)> {
    if !root.vault() {
        return Ok((local(root)?, None));
    }
    let mut child = command(root)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let output = BufReader::new(child.stdout.take().context("No Vault output")?);
    let mut session = Catalog { child, output };
    writeln!(
        session.child.stdin.as_mut().unwrap(),
        "catalog\t{}\t{}",
        root.bucket,
        root.path
    )?;
    let mut items = vec![];
    loop {
        let line = session.line()?;
        if line == "end" {
            break;
        }
        let mut parts = line.splitn(5, '\t');
        ensure!(parts.next() == Some("file"), "Expected a Vault file");
        let token = parts.next().context("Missing ID")?;
        let size = parts.next().context("Missing size")?.parse::<u64>()?;
        let path = parts.next().context("Missing name")?;
        let tags = parts
            .next()
            .unwrap_or_default()
            .replace(char::is_control, " ");
        let (bucket, rest) = token.split_once('/').context("Invalid bucket")?;
        let (object, blob) = rest.split_once('/').context("Invalid revision")?;
        ensure!(
            bucket == root.bucket
                && valid(path)
                && object.len() == 32
                && blob.len() == 64
                && rest.bytes().all(|b| b.is_ascii_hexdigit() || b == b'/'),
            "Invalid Vault entry"
        );
        if !root.recursive && path.contains('/') {
            continue;
        }
        let revision = format!("{blob}/{size}/{}", blake3::hash(line.as_bytes()));
        items.push(Item {
            key: Key {
                object: object.into(),
                revision,
            },
            path: path.into(),
            tags,
            size,
            mtime: None,
        });
    }
    Ok((items, Some(session)))
}

impl Catalog {
    fn line(&mut self) -> Result<String> {
        let mut line = String::new();
        (&mut self.output).take(1 << 20).read_line(&mut line)?;
        ensure!(
            line.pop() == Some('\n'),
            "Vault unavailable or helper needs updating"
        );
        Ok(line)
    }

    pub fn local_bytes(&mut self, root: &Root, key: &Key) -> Result<Option<Vec<u8>>> {
        let blob = key.revision.split('/').next().context("Missing revision")?;
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "read\t{}/{}/{blob}",
            root.bucket,
            key.object
        )?;
        let size = self.line()?;
        if size.starts_with("error\t") {
            return Ok(None);
        }
        let len = size.parse::<usize>()?;
        ensure!((1..=128 << 20).contains(&len), "Invalid photo size");
        let mut bytes = vec![0; len];
        self.output.read_exact(&mut bytes)?;
        Ok(Some(bytes))
    }
}
