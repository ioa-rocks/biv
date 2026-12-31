//! Explicitly selected collections. Only this executable links the index.
//! Reads of cached listings and thumbnails must work without any source.
mod photo;
mod source;

use anyhow::{Context, Result, bail, ensure};
use revision_index::{Index, Key, Kind, Query, Value};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FIELD: &str = "biv.photo.v1";

struct Root {
    id: i64,
    name: String,
    bucket: String,
    path: String,
    identity: String,
    label: String,
    report: String,
    recursive: bool,
}

impl Root {
    fn unfinished(&self) -> bool {
        // An empty report means the scan hasn't committed its final report.
        // Also recognize folders interrupted by earlier versions of BIV.
        matches!(
            self.report.as_str(),
            "" | "Not scanned yet" | "Scan in progress or interrupted · Rescan to resume"
        )
    }

    fn vault(&self) -> bool {
        !self.bucket.is_empty()
    }
    fn open(&self, db: &Path, create: bool) -> Result<Option<Index>> {
        Index::open(
            db,
            &format!("root/{}", self.id),
            FIELD,
            Kind::FullText,
            create,
        )
    }
}

fn data_dir() -> Result<PathBuf> {
    let dir = env::var_os("BIV_INDEX_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("XDG_DATA_HOME").map(|p| PathBuf::from(p).join("biv")))
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share/biv")))
        .context("No data directory")?;
    ensure!(dir.is_absolute(), "Expected an absolute data directory");
    Ok(dir)
}

fn location(base: &Path) -> Result<PathBuf> {
    let setting = base.join("index-dir");
    let dir = if env::var_os("BIV_INDEX_DIR").is_none() && setting.try_exists()? {
        let dir = PathBuf::from(fs::read_to_string(setting)?);
        ensure!(dir.is_absolute(), "Invalid saved index directory");
        dir
    } else {
        base.to_owned()
    };
    Ok(dir.join("collections.sqlite"))
}

fn can_choose_dir(base: &Path) -> Result<bool> {
    Ok(env::var_os("BIV_INDEX_DIR").is_none()
        && !base.join("index-dir").try_exists()?
        && !base.join("collections.sqlite").try_exists()?)
}

fn private_dir(dir: &Path) -> Result<u32> {
    let meta = dir.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == unsafe { libc::geteuid() },
        "Expected a private data directory (0700) at {}",
        dir.display()
    );
    Ok(meta.uid())
}

fn has_recursive_column(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('roots') WHERE name='recursive')",
        [],
        |r| r.get(0),
    )?)
}

fn roots(db: &Connection) -> Result<Vec<Root>> {
    // Existing profiles were always recursive. Migrate only when adding a folder.
    let recursive = if has_recursive_column(db)? {
        "recursive"
    } else {
        "1"
    };
    let mut q = db.prepare(&format!(
        "SELECT id,name,bucket,path,identity,label,report,{recursive} FROM roots ORDER BY name,id"
    ))?;
    Ok(q.query_map([], |r| {
        Ok(Root {
            id: r.get(0)?,
            name: r.get(1)?,
            bucket: r.get(2)?,
            path: r.get(3)?,
            identity: r.get(4)?,
            label: r.get(5)?,
            report: r.get(6)?,
            recursive: r.get(7)?,
        })
    })?
    .collect::<Result<_, _>>()?)
}

fn add(
    db: &Connection,
    name: &str,
    bucket: &str,
    dir: &str,
    label: &str,
    recursive: bool,
) -> Result<i64> {
    ensure!(
        !name.trim().is_empty()
            && name.len() <= 100
            && !name.chars().any(char::is_control)
            && name != "All Photos",
        "Choose a collection name"
    );
    ensure!(
        !dir.chars().any(char::is_control) && !label.chars().any(char::is_control),
        "Invalid path"
    );
    let (dir, identity, label) = if bucket.is_empty() {
        let base = Path::new(dir).canonicalize()?;
        ensure!(
            base.parent().is_some(),
            "Choose a folder below the filesystem root"
        );
        let id = source::identity(&base)?;
        let base = base.to_str().context("Expected a UTF-8 path")?.to_owned();
        ensure!(!base.chars().any(char::is_control), "Invalid path");
        (base.clone(), id, base)
    } else {
        ensure!(
            bucket.len() == 64 && bucket.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid bucket"
        );
        ensure!(
            dir.is_empty() || dir.split('/').all(|s| !matches!(s, "" | "." | "..")),
            "Invalid Vault path"
        );
        (
            dir.to_owned(),
            source::workspace()?
                .to_str()
                .context("Invalid workspace")?
                .to_owned(),
            format!("Vault · {label}/{dir}"),
        )
    };
    for root in roots(db)? {
        if root.bucket == bucket
            && (bucket.is_empty() || identity == root.identity)
            && (root.path == dir
                || (root.recursive && Path::new(&dir).starts_with(&root.path))
                || (recursive && Path::new(&root.path).starts_with(&dir)))
        {
            bail!(
                "Overlaps {} in {}. Rescan or forget that root first.",
                root.label,
                root.name
            );
        }
    }
    db.execute("INSERT INTO roots(name,bucket,path,identity,label,recursive,report) VALUES(?,?,?,?,?,?,'')",params![name,bucket,dir,identity,label,recursive])?;
    Ok(db.last_insert_rowid())
}

fn scan(root: &Root, path: &Path, progress: bool) -> Result<String> {
    let mut index = root.open(path, true)?.context("Could not enable index")?;
    let before = index.cursor()?;
    let (items, mut catalog) = match source::inventory(root) {
        Ok(inventory) => inventory,
        Err(e) => bail!(
            "Source unavailable. Previous index retained. {e} · Saved coverage · {}",
            coverage(&index, 0)?
        ),
    };
    let next = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_nanos()
        .to_string();
    index.reconcile(&before, &next, items.iter().map(|i| i.job()))?;
    let items: HashMap<_, _> = items
        .into_iter()
        .map(|i| (i.key.object.clone(), i))
        .collect();
    // Metadata-only objects can become available locally between scans.
    if root.vault() {
        let missing = index.without_artifact(photo::FORMAT)?;
        let retry = missing
            .iter()
            .filter_map(|k| items.get(&k.object))
            .map(|i| revision_index::Change::Refresh(i.job()))
            .collect::<Vec<_>>();
        if !retry.is_empty() {
            index.stage(&next, &format!("{next}+retry"), false, &retry)?;
        }
    }
    let mut cursor = String::new();
    let mut extracted = 0;
    let mut failed = 0;
    let pending = if progress { index.pending_count()? } else { 0 };
    let mut last_update = Instant::now();
    if progress {
        println!("progress\t0\t{pending}");
    }
    loop {
        let jobs = index.jobs(&cursor)?;
        if jobs.is_empty() {
            break;
        }
        for job in jobs {
            if progress && last_update.elapsed() >= Duration::from_millis(250) {
                println!("progress\t{}\t{pending}", extracted + failed);
                last_update = Instant::now();
            }
            cursor.clone_from(&job.key.object);
            let item = items.get(&cursor).context("Inventory changed")?;
            let bytes = match &mut catalog {
                Some(session) => session.local_bytes(root, &job.key)?,
                None => match source::original(root, &job.key) {
                    Ok(bytes) => Some(bytes),
                    Err(_) => {
                        failed += 1;
                        continue;
                    }
                },
            };
            let fields = photo::fields(bytes.as_deref(), item.mtime);
            let thumb = bytes.as_deref().and_then(photo::thumbnail);
            let value = Value::Text(format!("{fields}\t{}\t{}", item.path, item.tags));
            index.finish(
                job.key,
                value,
                thumb.as_deref().map(|bytes| (photo::FORMAT, bytes)),
            )?;
            extracted += 1;
        }
    }
    if progress {
        println!("progress\t{pending}\t{pending}");
    }
    let mut report = format!("{} · {extracted} processed", coverage(&index, failed)?);
    if failed > 0 {
        report.push_str(&format!(" · Could not read {failed}"));
    }
    Ok(report)
}

fn coverage(index: &Index, pending: usize) -> Result<String> {
    let mut total = pending;
    let mut located = 0;
    let mut no_gps = 0;
    let mut previews = 0;
    index.visit_with_artifact(photo::FORMAT, |_, value, has_preview| {
        if let Value::Text(text) = value {
            total += 1;
            if text.split('\t').nth(2).is_some_and(|gps| !gps.is_empty()) {
                located += 1;
            } else if has_preview {
                no_gps += 1;
            }
            previews += usize::from(has_preview);
        }
        Ok(())
    })?;
    let unchecked = total - located - no_gps;
    let mut counts = vec![format!(
        "{total} photo{}",
        if total == 1 { "" } else { "s" }
    )];
    for (count, label) in [
        (located, "on map"),
        (no_gps, "without GPS"),
        (unchecked, "GPS unchecked"),
    ] {
        if count > 0 {
            counts.push(format!("{count} {label}"));
        }
    }
    counts.push(format!(
        "{previews} cached preview{}",
        if previews == 1 { "" } else { "s" }
    ));
    Ok(counts.join(" · "))
}

struct Row {
    key: Key,
    root: usize,
    token: String,
    text: String,
    has_preview: bool,
}

fn gallery(path: &Path, roots: Vec<Root>, query: Option<&str>) -> Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut rows = vec![];
    let mut indexes = vec![];
    for root in &roots {
        // A cancelled first scan or forget can leave a root without a field.
        let Some(mut index) = root.open(path, false)? else {
            continue;
        };
        let i = indexes.len();
        if let Some(expr) = query {
            let keys = index.search(Query::Match(expr))?;
            for value in index.lookup(&keys)? {
                if let Some(Value::Text(text)) = value {
                    writeln!(out, "{}\t{}\t{text}", root.name, root.label)?;
                }
            }
            continue;
        }
        index.visit_with_artifact(photo::FORMAT, |key, value, has_preview| {
            let Value::Text(text) = value else {
                return Ok(());
            };
            let token =
                blake3::hash(format!("{}\0{}\0{}", root.id, key.object, key.revision).as_bytes())
                    .to_hex()
                    .to_string();
            rows.push(Row {
                key,
                root: i,
                token,
                text,
                has_preview,
            });
            Ok(())
        })?;
        indexes.push((root, index));
    }
    rows.sort_unstable_by(|a, b| {
        b.text
            .split('\t')
            .next()
            .cmp(&a.text.split('\t').next())
            .then_with(|| a.text.cmp(&b.text))
            .then_with(|| a.token.cmp(&b.token))
    });
    if query.is_some() {
        return Ok(out.flush()?);
    }
    let mut selected = HashMap::new();
    for row in rows {
        let root = indexes[row.root].0;
        let file = row.text.split('\t').nth(3).context("Invalid record")?;
        let name = file.rsplit('/').next().context("Missing filename")?;
        writeln!(
            out,
            "file\t{}\t{name}\t{}\t{}\t{}\t{}",
            row.token,
            row.text,
            root.name,
            root.label,
            u8::from(row.has_preview)
        )?;
        selected.insert(row.token, (row.root, row.key));
    }
    writeln!(out, "end")?;
    out.flush()?;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let (action, token) = line.split_once('\t').context("Expected a request")?;
        let (i, key) = selected.get(token).context("Unknown photo")?;
        let (root, index) = &indexes[*i];
        let result = match action {
            "thumb" => index
                .artifact(key, photo::FORMAT)?
                .context("No cached preview"),
            "read" if index.get(key)?.is_some() => source::original(root, key),
            _ => Err(anyhow::anyhow!("Collection changed. Refresh with F5.")),
        };
        match result {
            Ok(bytes) => {
                writeln!(out, "{}", bytes.len())?;
                out.write_all(&bytes)?;
            }
            Err(e) => writeln!(
                out,
                "error\t{}",
                e.to_string().replace(char::is_control, " ")
            )?,
        }
        out.flush()?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    // Keep decoder diagnostics on stderr. The GUI reads only the tagged stdout records.
    if args.first().is_some_and(|arg| arg == "--progress") {
        if let Err(error) = run(&args[1..], true) {
            println!(
                "error\t{}",
                error.to_string().replace(char::is_control, " ")
            );
            return Err(error);
        }
        return Ok(());
    }
    run(&args, false)
}

fn run(args: &[String], progress: bool) -> Result<()> {
    let action = args.first().map(String::as_str).unwrap_or("");
    if action == "--version" {
        println!("biv-index {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if action == "basemap" {
        io::stdout()
            .lock()
            .write_all(include_bytes!("../map/world.bin"))?;
        return Ok(());
    }
    let base = data_dir()?;
    let add_root = matches!(action, "add" | "add-vault");
    let options = match action {
        "add" => args.get(3..).unwrap_or_default(),
        "add-vault" => args.get(5..).unwrap_or_default(),
        _ => &[],
    };
    let recursive = options.first().is_none_or(|s| s != "--folder-only");
    let options = if recursive { options } else { &options[1..] };
    let storage = match options {
        [] => None,
        [flag, parent] if flag == "--store-in" => Some(Path::new(parent)),
        _ => bail!("Invalid collection options"),
    };
    // Serialize initial location selection with competing adds to the default database.
    let mut setup_lock = None;
    if add_root {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&base)?;
        private_dir(&base)?;
        let lock = fs::File::open(&base)?;
        lock.try_lock()
            .context("Another collection setup is running")?;
        setup_lock = Some(lock);
    }
    let path = if let Some(parent) = storage {
        ensure!(
            can_choose_dir(&base)?,
            "The index location is already configured"
        );
        ensure!(
            parent.is_absolute() && parent.is_dir(),
            "Choose an existing folder for the index"
        );
        let path = parent.join("biv/collections.sqlite");
        ensure!(
            !path.try_exists()?,
            "An index already exists at {}",
            path.display()
        );
        path
    } else {
        location(&base)?
    };
    if action == "setup" {
        println!("{}\t{}", u8::from(can_choose_dir(&base)?), path.display());
        return Ok(());
    }
    if action == "path" {
        println!("{}", path.display());
        return Ok(());
    }
    let write = add_root || matches!(action, "scan" | "forget");
    let parent = path.parent().unwrap();
    if storage.is_none() && parent != base && !path.try_exists()? {
        bail!(
            "Reconnect the drive containing the index at {}",
            path.display()
        );
    }
    if add_root {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    } else if !path.try_exists()? {
        match action {
            "names" | "roots" | "search" => return Ok(()),
            "serve" => {
                println!("end");
                return Ok(());
            }
            _ => bail!("Add a collection folder first"),
        }
    }
    let owner = private_dir(parent)?;
    let new_index = add_root && !path.try_exists()?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(action != "names")
        .create_new(new_index || storage.is_some())
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    // A rejected first folder must leave setup retryable at the same location.
    let created = if new_index {
        Some(tempfile::TempPath::try_from_path(&path)?)
    } else {
        None
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0 && meta.nlink() == 1 && meta.uid() == owner,
        "Expected a private index (0600)"
    );
    if write {
        file.try_lock()
            .context("Another collection update is running")?;
    }
    let access = if action == "names" {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let db = Connection::open_with_flags(&path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    if add_root {
        db.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS roots(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
            bucket TEXT NOT NULL,path TEXT NOT NULL,identity TEXT NOT NULL,label TEXT NOT NULL,report TEXT NOT NULL,
            recursive INTEGER NOT NULL DEFAULT 1);")?;
        if !has_recursive_column(&db)? {
            db.execute(
                "ALTER TABLE roots ADD COLUMN recursive INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
    }
    let arg = |n| args.get(n).map(String::as_str).context("Missing argument");
    let id = match action {
        "add" => add(&db, arg(1)?, "", arg(2)?, "", recursive)?,
        "add-vault" => add(&db, arg(1)?, arg(2)?, arg(3)?, arg(4)?, recursive)?,
        "scan" | "forget" => arg(1)?.parse()?,
        "serve" | "search" => {
            let mut list = roots(&db)?;
            if action == "serve"
                && let Some(name) = args.get(1)
            {
                list.retain(|r| r.name == *name);
            }
            return gallery(
                &path,
                list,
                if action == "search" {
                    Some(arg(1)?)
                } else {
                    None
                },
            );
        }
        "names" => {
            let mut names =
                db.prepare("SELECT DISTINCT name FROM roots ORDER BY name COLLATE NOCASE, name")?;
            for name in names.query_map([], |row| row.get::<_, String>(0))? {
                println!("{}", name?);
            }
            return Ok(());
        }
        "roots" => {
            let status = args.get(1).is_some_and(|s| s == "--status");
            // All folders share the writer lock. Never offer Resume while a
            // scan is still running, even if it belongs to another window.
            let busy = match file.try_lock_shared() {
                Ok(()) => {
                    file.unlock()?;
                    false
                }
                Err(fs::TryLockError::WouldBlock) => true,
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            };
            for root in roots(&db)? {
                let scope = if root.recursive {
                    "Includes subfolders"
                } else {
                    "This folder only"
                };
                let (action, report) = if root.unfinished() {
                    let pending = match root.open(&path, false)? {
                        Some(index) => index.pending_count()?,
                        None => 0,
                    };
                    let mut report = String::from(if busy {
                        "Scan unfinished"
                    } else {
                        "Scan stopped"
                    });
                    if pending > 0 {
                        report.push_str(&format!(" · {pending} pending"));
                    }
                    ("resume", report)
                } else {
                    ("rescan", root.report)
                };
                print!(
                    "{}\t{}\t{}\t{scope} · {report}",
                    root.id, root.name, root.label
                );
                if status {
                    print!("\t{}", if busy { "busy" } else { action });
                }
                println!();
            }
            return Ok(());
        }
        _ => bail!(
            "Expected add, add-vault, scan, forget, names, roots, path, setup, search or serve"
        ),
    };
    if storage.is_some() && parent != base {
        let mut setting = tempfile::NamedTempFile::new_in(&base)?;
        setting.write_all(parent.as_os_str().as_encoded_bytes())?;
        setting.persist_noclobber(base.join("index-dir"))?;
    }
    if let Some(created) = created {
        created.keep()?;
    }
    drop(setup_lock);
    if progress && add_root {
        println!("folder-added");
    }
    let root = roots(&db)?
        .into_iter()
        .find(|r| r.id == id)
        .context("Unknown root")?;
    if action == "forget" {
        if let Some(index) = root.open(&path, false)? {
            index.forget()?
        }
        db.execute("DELETE FROM roots WHERE id=?", [id])?;
        return Ok(());
    }
    db.execute("UPDATE roots SET report='' WHERE id=?", [id])?;
    let vips = libvips::VipsApp::new("biv-index", false).map_err(|e| anyhow::anyhow!("{e}"))?;
    vips.concurrency_set(1);
    vips.cache_set_max(0);
    let result = scan(&root, &path, progress);
    let report = match &result {
        Ok(s) => s.clone(),
        Err(e) => format!("Scan failed · {e}").replace(char::is_control, " "),
    };
    db.execute("UPDATE roots SET report=? WHERE id=?", params![report, id])?;
    println!("{}", result?);
    Ok(())
}
