//! Listing, history and identity are independent of GTK and the image loader.
use super::super::is_supported_image;
use std::path::{Path, PathBuf};

pub(super) type Discovery<I> = Box<dyn FnOnce() -> Option<Section<I>> + Send>;

pub(super) trait Source: Send + Sync + 'static {
    type Id: Clone + Eq + Send + 'static;

    // Called on the UI thread for desktop shortcuts. Return IDs only. Actual
    // directory or album enumeration belongs in list() on the worker.
    fn places(&self) -> Vec<Section<Self::Id>> {
        Vec::new()
    }

    fn discover(&self) -> Option<Discovery<Self::Id>> {
        None
    }

    fn gallery(&self, _: &str) -> Option<Self::Id> {
        None
    }

    fn index_target(&self, _: &Self::Id) -> Option<super::gallery::Target> {
        None
    }

    fn is_gallery(&self, _: &Self::Id) -> bool {
        false
    }

    fn is_remote(&self, _: &Self::Id) -> bool {
        false
    }

    fn folder<'a>(&self, _: &'a Self::Id) -> Option<&'a Path> {
        None
    }

    fn breadcrumbs(&self, _: &Self::Id) -> Vec<(Self::Id, String)> {
        Vec::new()
    }

    fn list(&self, location: &Self::Id) -> Result<Listing<Self::Id>, String>;

    // Bridge to the viewer's cache/loader protocol. For a collection this is
    // an opaque cache key, never a path to open on the local filesystem.
    fn viewer_key(&self, image: &Self::Id) -> PathBuf;

    fn image(&self, image: &Self::Id) -> super::BrowserImage {
        super::BrowserImage::File(self.viewer_key(image))
    }

    const SEARCH_HINT: &'static str = "Find by name";
    const HAS_THUMBNAILS: bool = false;
    fn thumbnail(&self, _: &Self::Id, _: i32) -> Result<super::thumbnails::Pixels, String> {
        Err("No thumbnail provider".into())
    }
}

pub(super) struct Section<I> {
    pub title: &'static str,
    pub places: Vec<Place<I>>,
    pub empty: &'static str,
}

pub(super) struct Place<I> {
    pub name: String,
    pub icon: &'static str,
    pub location: I,
}

pub(super) struct Listing<I> {
    // A remote folder owns its own reader. History keeps only IDs, while the
    // browser, viewer and already queued reads retain the exact listing.
    pub reader: Option<super::RemoteReader>,
    pub title: String,
    pub parent: Option<I>,
    pub entries: Vec<Entry<I>>,
}

pub(super) struct Entry<I> {
    pub id: I,
    pub name: String,
    pub folder: bool,
    pub keywords: Vec<String>,
    pub has_cached_preview: bool,
    // Display only. Gallery reads still use the revision-qualified viewer key.
    pub source_path: Option<std::sync::Arc<str>>,
}

pub(super) fn local_trail(location: &Path) -> Vec<(PathBuf, String)> {
    // No filesystem calls here. The folder might be on a sleeping NAS.
    let home = gtk::glib::home_dir();
    let mut trail = Vec::new();
    for path in location.ancestors().take(3) {
        if path == home {
            trail.push((home, "Home".into()));
            break;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "File System".into());
        trail.push((path.to_owned(), name));
    }
    trail.reverse();
    trail
}

// Wrap native IDs during enumeration so the mixed browser needs no second
// allocation or pass over large directories. Direct launches keep plain paths.
pub(super) fn list_files<I: Ord>(
    location: &Path,
    wrap: impl Fn(PathBuf) -> I,
) -> Result<Listing<I>, String> {
    let mut entries = Vec::new();
    let error = |e| format!("Cannot read {} — {e}", location.display());
    for item in location.read_dir().map_err(error)? {
        let item = item.map_err(error)?;
        let path = item.path();
        let Ok(mut kind) = item.file_type() else {
            continue;
        };
        // Use the type returned by readdir where available. Only follow
        // links for classification, and never descend during a listing.
        if kind.is_symlink() {
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            kind = metadata.file_type();
        }
        if kind.is_dir() || (kind.is_file() && is_supported_image(&path)) {
            entries.push(Entry {
                name: item.file_name().to_string_lossy().into_owned(),
                id: wrap(path),
                keywords: Vec::new(),
                has_cached_preview: false,
                source_path: None,
                folder: kind.is_dir(),
            });
        }
    }
    entries.sort_unstable_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.id.cmp(&b.id)));
    Ok(Listing {
        reader: None,
        title: location.display().to_string(),
        parent: location.parent().map(|p| wrap(p.to_owned())),
        entries,
    })
}

pub(super) struct Collection(pub Vec<PathBuf>);

impl Source for Collection {
    type Id = usize;

    fn list(&self, _: &usize) -> Result<Listing<usize>, String> {
        Ok(Listing {
            reader: None,
            title: "Collection".into(),
            parent: None,
            entries: self
                .0
                .iter()
                .enumerate()
                .map(|(id, key)| Entry {
                    id,
                    name: key
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    keywords: Vec::new(),
                    folder: false,
                    has_cached_preview: false,
                    source_path: None,
                })
                .collect(),
        })
    }

    fn viewer_key(&self, image: &usize) -> PathBuf {
        self.0[*image].clone()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Visit<I> {
    pub location: I,
    pub selected: Option<I>,
    pub query: String,
}

impl<I> Visit<I> {
    pub fn new(location: I, selected: Option<I>) -> Self {
        Self {
            location,
            selected,
            query: String::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Travel {
    Back,
    Forward,
    New,
    Refresh,
}

pub(super) struct History<I> {
    pub current: Visit<I>,
    pub back: Vec<Visit<I>>,
    pub forward: Vec<Visit<I>>,
}

impl<I: Eq> History<I> {
    pub fn new(current: Visit<I>) -> Self {
        Self {
            current,
            back: vec![],
            forward: vec![],
        }
    }

    // Only commit after the source successfully lists the destination.
    pub fn commit(&mut self, travel: Travel, next: Visit<I>) {
        let old = std::mem::replace(&mut self.current, next);
        match travel {
            Travel::New => {
                self.back.push(old);
                self.forward.clear();
            }
            Travel::Back => {
                self.forward.push(old);
                // A failed remote hop may have taken us straight back to
                // the last native folder. Keep skipped visits for Forward.
                while let Some(visit) = self.back.pop() {
                    if visit.location == self.current.location {
                        break;
                    }
                    self.forward.push(visit);
                }
            }
            Travel::Forward => {
                self.forward.pop();
                self.back.push(old);
            }
            Travel::Refresh => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_before_images_and_accepts_empty_locations() {
        let root = std::env::temp_dir().join(format!("biv-list-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for name in ["z", "folder.jpg"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        for name in ["B.png", "a.JPG", "notes.txt"] {
            // A listing must not depend on decodable bytes.
            std::fs::write(root.join(name), b"not an image").unwrap();
        }
        let listing = list_files(&root, std::convert::identity).unwrap();
        let empty = list_files(&root.join("z"), std::convert::identity).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(empty.entries.is_empty());
        assert_eq!(empty.parent, Some(root.clone()));
        assert!(list_files(&root, std::convert::identity).is_err());
        assert_eq!(
            listing
                .entries
                .iter()
                .map(|e| (e.name.as_str(), e.folder))
                .collect::<Vec<_>>(),
            [
                ("folder.jpg", true),
                ("z", true),
                ("B.png", false),
                ("a.JPG", false)
            ]
        );
    }

    #[test]
    fn history_preserves_filter_and_selection_until_a_new_branch() {
        let mut root = Visit::new(1, Some(2));
        root.query = "travel".into();
        let child = Visit::new(2, Some(42));
        let mut h = History::new(root.clone());
        h.commit(Travel::New, child.clone());
        h.commit(Travel::Back, h.back.last().unwrap().clone());
        assert_eq!(h.current, root);
        h.commit(Travel::Refresh, h.current.clone());
        h.commit(Travel::Forward, h.forward.last().unwrap().clone());
        assert_eq!(h.current, child);
        h.commit(Travel::Back, h.back.last().unwrap().clone());
        h.commit(Travel::New, Visit::new(3, None));
        assert!(h.forward.is_empty());
        assert_eq!(h.back, [root]);
    }

    #[test]
    fn collection_identity_is_independent_of_duplicate_labels() {
        let source = Collection(vec!["/opaque/9/a.jpg".into(), "/opaque/2/a.jpg".into()]);
        let listing = source.list(&0).unwrap();
        assert!(listing.parent.is_none());
        let rows = listing.entries;
        assert_eq!(rows[0].name, rows[1].name);
        assert_ne!(rows[0].id, rows[1].id);
        assert_eq!(source.viewer_key(&rows[1].id), source.0[1]);
    }
}
