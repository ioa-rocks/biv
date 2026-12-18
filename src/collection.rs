//! Original bytes are requested on the loader thread, one position at a time.
//! The key is only for frame caching and format detection, never file I/O.
use super::*;

pub(super) type Reader = Box<dyn FnMut(usize) -> Result<Vec<u8>, String> + Send>;

pub(super) fn key(i: usize, name: String) -> PathBuf {
    let label = name.replace(|c: char| c == '/' || c.is_control(), "_");
    let label = match label.as_str() {
        "" | "." | ".." => "image",
        other => other,
    };
    PathBuf::from(format!("/biv-selection/{i}/{label}"))
}

pub(super) fn position(path: &Path) -> Option<usize> {
    path.parent()?.file_name()?.to_str()?.parse().ok()
}

pub(super) fn fetch(reader: &mut Reader, path: &Path) -> Result<Arc<[u8]>, String> {
    let index = position(path).ok_or("invalid collection index")?;
    reader(index).map(Arc::from)
}

/// Open an ordered read-only collection in the current window. Escape returns
/// to the previous child. The reader is dropped when the loader exits.
pub fn open_collection(
    window: &gtk::ApplicationWindow,
    names: Vec<String>,
    index: usize,
    read: impl FnMut(usize) -> Result<Vec<u8>, String> + Send + 'static,
) -> Result<(), String> {
    if index >= names.len() {
        return Err("empty or changed selection".into());
    }
    let paths = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| key(i, name))
        .collect();
    build_ui(
        window,
        Start::View(paths, index),
        Some(Box::new(read)),
        Default::default(),
    );
    Ok(())
}

/// Browse a real file or directory with native file actions.
pub fn open_path(window: &gtk::ApplicationWindow, path: &Path) -> Result<(), String> {
    build_ui(
        window,
        local_selection(path, false)?,
        None,
        Default::default(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_and_unsafe_labels_keep_their_positions() {
        for (i, name) in ["a.jpg", "a.jpg", "../a.jpg", "..", "", "/"]
            .iter()
            .enumerate()
        {
            let path = key(i, name.to_string());
            assert_eq!(position(&path), Some(i));
            assert_eq!(path.components().count(), 4);
        }
    }
}
