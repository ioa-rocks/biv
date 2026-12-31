//! Fabric stays outside the viewer. Discovery is a one-shot worker job.
//! Only opening a bucket starts a session. Neither path invokes the offline CLI.
//! Each session lists one folder and serves reads of its listed revisions.
//! Metadata uses tab-separated UTF-8 lines. Image data follows a byte count.
use super::*;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Mutex;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Location {
    Local(PathBuf),
    Gallery(String),
    Indexed(PathBuf),
    Folder(Arc<Bucket>, PathBuf),
    // Relative bucket/object/revision/name. Native viewer paths are absolute.
    Photo(PathBuf),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Bucket {
    id: String,
    name: String,
}

pub(super) struct Desktop {
    pub standalone: bool,
}

impl Source for Desktop {
    type Id = Location;
    const HAS_THUMBNAILS: bool = true;

    fn places(&self) -> Vec<Section<Location>> {
        let mut sections = places::filesystem();
        if let Some(location) = self.gallery("") {
            sections.insert(
                1,
                Section {
                    title: "Collections",
                    empty: "",
                    places: vec![Place {
                        name: "All Photos".into(),
                        icon: "view-grid-symbolic",
                        location,
                    }],
                },
            );
        }
        sections
    }

    fn gallery(&self, name: &str) -> Option<Location> {
        self.standalone.then(|| Location::Gallery(name.to_owned()))
    }

    fn is_gallery(&self, id: &Location) -> bool {
        matches!(id, Location::Gallery(_) | Location::Indexed(_))
    }

    fn index_target(&self, id: &Location) -> Option<gallery::Target> {
        Some(match id {
            Location::Local(path) => gallery::Target::Folder(path.to_str()?.into()),
            Location::Folder(bucket, path) => gallery::Target::Vault(
                bucket.id.clone(),
                path.to_str()?.into(),
                bucket.name.clone(),
            ),
            _ => return None,
        })
    }

    fn discover(&self) -> Option<Discovery<Location>> {
        self.standalone.then_some(Box::new(buckets))
    }

    fn folder<'a>(&self, location: &'a Location) -> Option<&'a Path> {
        match location {
            Location::Local(path) => Some(path),
            _ => None,
        }
    }

    fn breadcrumbs(&self, location: &Location) -> Vec<(Location, String)> {
        match location {
            Location::Local(path) => local_trail(path)
                .into_iter()
                .map(|(p, n)| (Location::Local(p), n))
                .collect(),
            Location::Folder(bucket, path) => {
                let mut trail = path
                    .ancestors()
                    .take(3)
                    .map(|p| {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| bucket.name.clone());
                        (Location::Folder(bucket.clone(), p.into()), name)
                    })
                    .collect::<Vec<_>>();
                trail.reverse();
                trail
            }
            Location::Gallery(_) | Location::Photo(_) | Location::Indexed(_) => vec![],
        }
    }

    fn list(&self, location: &Location) -> Result<Listing<Location>, String> {
        match location {
            Location::Local(path) => list_files(path, Location::Local),
            Location::Gallery(name) => {
                let mut cmd = Command::new(gallery::helper()?);
                cmd.arg("serve").stderr(Stdio::null());
                if !name.is_empty() {
                    cmd.arg(name);
                }
                Session::start(cmd)
                    .ok_or(gallery::MISSING)?
                    .gallery(name)
                    .map_err(|_| {
                        "Could not read the collection index. Check its permissions and version."
                            .into()
                    })
            }
            Location::Folder(bucket, path) => Session::start(command().ok_or(OFFLINE)?)
                .ok_or(OFFLINE)?
                .list(bucket, path)
                .map_err(|_| OFFLINE.into()),
            Location::Photo(_) | Location::Indexed(_) => Err("Expected a folder".into()),
        }
    }

    fn viewer_key(&self, image: &Location) -> PathBuf {
        match image {
            Location::Local(p) | Location::Photo(p) | Location::Indexed(p) => p.clone(),
            Location::Gallery(_) | Location::Folder(_, _) => unreachable!("folder is not an image"),
        }
    }

    fn is_remote(&self, id: &Location) -> bool {
        matches!(id, Location::Folder(..))
    }

    fn thumbnail(&self, image: &Location, edge: i32) -> Result<thumbnails::Pixels, String> {
        match image {
            Location::Local(path) => thumbnails::file_preview(path, edge),
            _ => Err("Expected a local image".into()),
        }
    }
}

const OFFLINE: &str = "Vault unavailable. Start Fabric and press F5.";

fn command() -> Option<Command> {
    let state = env::var_os("BIV_FABRIC_STATE")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/fabric-rs")))?;
    if !state
        .join("store/vault/control.sock")
        .metadata()
        .ok()?
        .file_type()
        .is_socket()
    {
        return None;
    }
    let helper = env::var_os("BIV_VAULT_HELPER")
        .map(PathBuf::from)
        .or_else(|| {
            env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("biv-vault"))
        })?;
    let mut cmd = Command::new(helper);
    cmd.arg(state).stderr(Stdio::null());
    Some(cmd)
}

fn buckets() -> Option<Section<Location>> {
    let output = command()?.arg("buckets").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let mut places = vec![];
    for line in std::str::from_utf8(&output.stdout).ok()?.lines() {
        let (id, name) = line.split_once('\t')?;
        if !hex(id, 64) || name.chars().any(char::is_control) {
            return None;
        }
        let bucket = Bucket {
            id: id.into(),
            name: name.into(),
        };
        places.push(Place {
            name: name.into(),
            icon: "folder-remote-symbolic",
            location: Location::Folder(Arc::new(bucket), PathBuf::new()),
        });
    }
    Some(Section {
        title: "Vault",
        empty: "No buckets",
        places,
    })
}

struct Session {
    child: Option<Child>,
    input: std::process::ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Session {
    fn start(mut command: Command) -> Option<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let output = BufReader::new(child.stdout.take()?);
        let input = child.stdin.take()?;
        Some(Session {
            child: Some(child),
            input,
            output,
        })
    }

    fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        (&mut self.output).take(1 << 20).read_line(&mut line)?;
        if line.pop() != Some('\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(line)
    }

    fn list(mut self, bucket: &Arc<Bucket>, folder: &Path) -> io::Result<Listing<Location>> {
        let mut entries = vec![];
        writeln!(self.input, "list\t{}\t{}", bucket.id, folder.display())?;
        loop {
            let line = self.line()?;
            let fields = line.split('\t').collect::<Vec<_>>();
            let (name, id, keywords) = match fields.as_slice() {
                ["end"] => break,
                ["dir", name] if valid_name(name) => (
                    *name,
                    Location::Folder(bucket.clone(), folder.join(name)),
                    vec![],
                ),
                ["file", token, name, tags @ ..]
                    if valid_name(name) && valid_token(token, &bucket.id) =>
                {
                    let key = Path::new(token).join(name);
                    (
                        *name,
                        Location::Photo(key),
                        tags.iter().map(|s| s.to_string()).collect(),
                    )
                }
                _ => return Err(io::ErrorKind::InvalidData.into()),
            };
            entries.push(Entry {
                has_cached_preview: false,
                source_path: None,
                folder: matches!(id, Location::Folder(..)),
                id,
                name: name.into(),
                keywords,
            });
        }
        entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
        // Folder-only levels have no need for a live process.
        let reader = entries
            .iter()
            .any(|e| !e.folder)
            .then(|| self.reader(false));
        Ok(Listing {
            reader,
            title: Path::new(&bucket.name).join(folder).display().to_string(),
            parent: folder
                .parent()
                .map(|p| Location::Folder(bucket.clone(), p.to_owned())),
            entries,
        })
    }

    fn gallery(mut self, name: &str) -> io::Result<Listing<Location>> {
        let mut entries = vec![];
        loop {
            let line = self.line()?;
            if line == "end" {
                break;
            }
            let fields = line.split('\t').collect::<Vec<_>>();
            let ["file", token, file, date, camera, gps, other @ ..] = fields.as_slice() else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            if !hex(token, 64)
                || !valid_name(file)
                || fields.iter().any(|s| s.chars().any(char::is_control))
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let key = Path::new("gallery").join(token).join(file);
            let (other, has_cached_preview) = match other {
                [metadata @ .., flag @ ("0" | "1")] if metadata.len() == 4 => {
                    (metadata, *flag == "1")
                }
                // Earlier helpers didn't report whether a preview was saved.
                _ => (other, false),
            };
            let [relative, tags, collection, root] = other else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            let source_path = Path::new(root).join(relative).display().to_string();
            // Keep the first three metadata slots stable, even when absent.
            // Never interpret a camera name or a Vault tag as coordinates.
            let mut keywords = vec![date.to_string(), camera.to_string(), gps.to_string()];
            keywords.push(collection.to_string());
            if !tags.is_empty() {
                keywords.push(tags.to_string());
            }
            entries.push(Entry {
                has_cached_preview,
                source_path: Some(source_path.into()),
                id: Location::Indexed(key),
                name: file.to_string(),
                folder: false,
                keywords,
            });
        }
        Ok(Listing {
            title: if name.is_empty() {
                "All Photos".into()
            } else {
                name.into()
            },
            parent: (!name.is_empty()).then(|| Location::Gallery(String::new())),
            reader: (!entries.is_empty()).then(|| self.reader(true)),
            entries,
        })
    }

    fn reader(self, gallery: bool) -> RemoteReader {
        let session = Mutex::new(Some(self));
        Arc::new(move |key, rendition| {
            let offline = if gallery {
                "Collection unavailable. Refresh with F5."
            } else {
                OFFLINE
            };
            let mut slot = session.lock().map_err(|_| offline)?;
            // A truncated or malformed reply invalidates the stream.
            match slot.as_mut().ok_or(offline)?.read(key, gallery, rendition) {
                Ok(result) => result,
                Err(_) => {
                    *slot = None;
                    Err(offline.into())
                }
            }
        })
    }

    fn read(
        &mut self,
        key: &Path,
        gallery: bool,
        rendition: Rendition,
    ) -> io::Result<Result<Vec<u8>, String>> {
        let token = key
            .parent()
            .and_then(Path::to_str)
            .ok_or(io::ErrorKind::InvalidData)?;
        let (action, token, max) = if gallery {
            let token = token
                .strip_prefix("gallery/")
                .ok_or(io::ErrorKind::InvalidData)?;
            match rendition {
                Rendition::Preview => ("thumb", token, 4 << 20),
                Rendition::Original => ("read", token, 512 << 20),
            }
        } else {
            ("read", token, 128 << 20)
        };
        writeln!(self.input, "{action}\t{token}")?;
        let line = self.line()?;
        if let Some(message) = line.strip_prefix("error\t") {
            return Ok(Err(message.to_owned()));
        }
        let len = line
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=max).contains(n))
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut bytes = vec![0; len];
        self.output.read_exact(&mut bytes)?;
        Ok(Ok(bytes))
    }
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn valid_token(token: &str, bucket: &str) -> bool {
    let Some((id, rest)) = token.split_once('/') else {
        return false;
    };
    let Some((object, blob)) = rest.split_once('/') else {
        return false;
    };
    id == bucket && hex(object, 32) && hex(blob, 64)
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains('/') && !name.chars().any(char::is_control)
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            gio::spawn_blocking(move || {
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_keys_cannot_point_to_local_paths_or_other_buckets() {
        let bucket = "a".repeat(64);
        let token = format!("{bucket}/{}/{}", "b".repeat(32), "c".repeat(64));
        assert!(valid_token(&token, &bucket));
        assert!(!valid_token(&token, &"d".repeat(64)));
        assert!(!valid_token(&format!("/{token}"), &bucket));
        assert!(!valid_token(&format!("{token}/.."), &bucket));
        for name in [
            "", ".", "..", "a/b", "/a.jpg", "a\tb.jpg", "a\nb.jpg", "a\0b",
        ] {
            assert!(!valid_name(name));
        }
    }
}
