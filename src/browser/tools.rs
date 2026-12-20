//! Host-supplied folder actions. A handle expires with its listing so a
//! delayed search cannot replace the contents of another folder.
use super::*;
use std::collections::HashSet;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum BrowserImage {
    File(PathBuf),
    Item(usize),
}

type Subset = Option<HashSet<BrowserImage>>;

#[derive(Clone)]
pub struct FolderView {
    images: Rc<dyn Fn() -> Vec<BrowserImage>>,
    restrict: Rc<dyn Fn(Subset)>,
}

impl FolderView {
    /// Images matching the current text search and host filter, in display order.
    pub fn images(&self) -> Vec<BrowserImage> {
        (self.images)()
    }

    /// Restrict both the browser and the viewer's next/previous sequence.
    pub fn show_only(&self, images: impl IntoIterator<Item = BrowserImage>) {
        (self.restrict)(Some(images.into_iter().collect()))
    }

    pub fn clear_filter(&self) {
        (self.restrict)(None)
    }
}

#[derive(Default)]
pub(super) struct Tools {
    pub bar: gtk::Box,
    pub subset: Rc<RefCell<Subset>>,
    listing: Cell<u64>,
}

impl<S: Source> Browser<S> {
    pub(super) fn folder_tools(self: &Rc<Self>, location: &S::Id) {
        let Some(panel) = &self.panel else { return };
        let Some(path) = self.source.folder(location) else {
            return;
        };
        let bar = &self.tools.bar;
        while let Some(child) = bar.first_child() {
            bar.remove(&child)
        }
        let listing = self.tools.listing.get() + 1;
        self.tools.listing.set(listing);
        let weak = Rc::downgrade(self);
        let current = move || {
            weak.upgrade()
                .filter(|b| b.tools.listing.get() == listing && !b.loading.get())
        };
        let images = {
            let current = current.clone();
            Rc::new(move || {
                let Some(b) = current() else { return vec![] };
                b.selection
                    .iter::<glib::Object>()
                    .flatten()
                    .filter_map(|obj| {
                        let row = entry::<S::Id>(&obj);
                        (!row.folder).then(|| b.source.image(&row.id))
                    })
                    .collect()
            })
        };
        let restrict = Rc::new(move |subset| {
            let Some(b) = current() else { return };
            b.tools.subset.replace(subset);
            b.filter.changed(gtk::FilterChange::Different);
            b.empty_message();
            b.scroll_to_selection();
            b.update_preview();
        });
        (panel.on_folder)(path, bar, FolderView { images, restrict });
    }
}
