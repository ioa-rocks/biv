//! Host-supplied folders and lazy image bytes. Names are display data.
//! Only the provider can turn a collection index into bytes.
use super::*;

pub enum TreeItem {
    Folder(String),
    Image {
        index: usize,
        name: String,
        keywords: Vec<String>,
    },
}

pub trait ImageTree: Send + Sync + 'static {
    fn title(&self) -> &str;
    fn list(&self, folder: &Path) -> Result<Vec<TreeItem>, String>;
    /// Indices must remain stable across listings for this browser session.
    fn read(&self, index: usize) -> Result<Vec<u8>, String>;
}

#[derive(Clone)]
pub(super) struct Tree(pub Arc<dyn ImageTree>);

impl Source for Tree {
    type Id = PathBuf;
    const SEARCH_HINT: &'static str = "Find by name or tag";
    const HAS_THUMBNAILS: bool = true;

    fn folder<'a>(&self, path: &'a PathBuf) -> Option<&'a Path> {
        Some(path)
    }

    fn list(&self, folder: &PathBuf) -> Result<Listing<PathBuf>, String> {
        let mut entries = vec![];
        for item in self.0.list(folder)? {
            let (name, index, keywords) = match item {
                TreeItem::Folder(name) => (name, None, Vec::new()),
                TreeItem::Image {
                    index,
                    name,
                    keywords,
                } if is_supported_image(Path::new(&name)) => (name, Some(index), keywords),
                _ => continue,
            };
            if name.contains('/')
                || matches!(name.as_str(), "" | "." | "..")
                || name.chars().any(char::is_control)
            {
                return Err("Invalid collection entry".into());
            }
            let id = match index {
                Some(index) => collection::key(index, name.clone()),
                None => folder.join(&name),
            };
            entries.push(Entry {
                has_cached_preview: false,
                source_path: None,
                id,
                name,
                keywords,
                folder: index.is_none(),
            });
        }
        entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
        let title = Path::new(self.0.title()).join(folder).display().to_string();
        Ok(Listing {
            reader: None,
            title,
            parent: folder.parent().map(Path::to_owned),
            entries,
        })
    }

    fn breadcrumbs(&self, location: &PathBuf) -> Vec<(PathBuf, String)> {
        let mut trail = location
            .ancestors()
            .take(3)
            .map(|p| {
                (
                    p.to_owned(),
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| self.0.title().to_owned()),
                )
            })
            .collect::<Vec<_>>();
        trail.reverse();
        trail
    }

    fn image(&self, image: &PathBuf) -> BrowserImage {
        BrowserImage::Item(collection::position(image).expect("tree image key"))
    }

    fn viewer_key(&self, image: &PathBuf) -> PathBuf {
        image.clone()
    }

    fn thumbnail(&self, image: &PathBuf, edge: i32) -> Result<thumbnails::Pixels, String> {
        let bytes = self
            .0
            .read(collection::position(image).ok_or("Invalid image index")?)?;
        thumbnails::bytes_preview(image, &bytes, edge)
    }
}

pub type FolderCallback = Rc<dyn Fn(&Path, &gtk::Box, tools::FolderView)>;

/// Additional places and folder actions owned by the embedding application.
#[derive(Clone)]
pub struct BrowserPanel {
    pub widget: gtk::Box,
    pub on_folder: FolderCallback,
}

#[derive(Clone, Default)]
pub(crate) struct Options {
    pub panel: Option<BrowserPanel>,
    pub tree: Option<Arc<dyn ImageTree>>,
}

pub fn browse_tree(
    window: &gtk::ApplicationWindow,
    tree: Arc<dyn ImageTree>,
    folder: &Path,
    panel: BrowserPanel,
) {
    let read = tree.clone();
    build_ui(
        window,
        Start::Browse(folder.to_owned(), None),
        Some(Box::new(move |i| read.read(i))),
        Options {
            panel: Some(panel),
            tree: Some(tree),
        },
    );
}

pub fn browse_path(
    window: &gtk::ApplicationWindow,
    path: &Path,
    panel: BrowserPanel,
) -> Result<(), String> {
    build_ui(
        window,
        local_selection(path, false)?,
        None,
        Options {
            panel: Some(panel),
            tree: None,
        },
    );
    Ok(())
}
