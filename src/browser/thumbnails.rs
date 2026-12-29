//! A bound GTK cell may be many screens away. Only start work for cells
//! intersecting the viewport, and reconsider the viewport after every result.
use super::*;
use gtk::graphene::Rect;

pub(super) const EDGE: i32 = 180;
const PREVIEW_EDGE: i32 = 1280;

pub(super) type Pixels = (i32, i32, Vec<u8>);

pub(super) fn bytes_preview(path: &Path, bytes: &[u8], edge: i32) -> Result<Pixels, String> {
    init_vips()?;
    let (data, orientation) = if is_raw_image(path) {
        let info = parse_raw_file(bytes)?;
        (&bytes[info.preview], info.orientation)
    } else {
        (bytes, 1)
    };
    let image = ops::thumbnail_buffer_with_opts(
        data,
        edge,
        &ops::ThumbnailBufferOptions {
            height: edge,
            size: ops::Size::Down,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    rgba_pixels(orient_upright(image, orientation)?)
}

pub(super) fn file_preview(path: &Path, edge: i32) -> Result<Pixels, String> {
    init_vips()?;
    if is_raw_image(path) || path.to_str().is_none() {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        return bytes_preview(path, &bytes, edge);
    }
    let image = ops::thumbnail_with_opts(
        path.to_str().unwrap(),
        edge,
        &ops::ThumbnailOptions {
            height: edge,
            size: ops::Size::Down,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    rgba_pixels(image)
}

pub(super) struct Previews<I> {
    // GTK unbind removes the cell, releasing its texture. Keep no originals.
    pub pending: RefCell<HashMap<gtk::Image, I>>,
    pub pane: gtk::Box,
    picture: gtk::Picture,
    message: gtk::Label,
    caption: gtk::Label,
    generation: Cell<u64>,
    ready: RefCell<Option<I>>,
    busy: Cell<bool>,
    remote_busy: Cell<bool>,
    scheduled: Cell<bool>,
}

impl<I> Default for Previews<I> {
    fn default() -> Self {
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane.add_css_class("biv-preview");
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .build();
        let message = gtk::Label::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        message.add_css_class("dim-label");
        let stage = gtk::Overlay::new();
        stage.set_vexpand(true);
        stage.set_child(Some(&picture));
        stage.add_overlay(&message);
        let caption = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .single_line_mode(true)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();
        pane.append(&stage);
        pane.append(&caption);
        Self {
            pane,
            picture,
            message,
            caption,
            generation: Cell::new(0),
            ready: RefCell::new(None),
            pending: Default::default(),
            busy: Cell::new(false),
            remote_busy: Cell::new(false),
            scheduled: Cell::new(false),
        }
    }
}

enum Target {
    Tile(glib::WeakRef<gtk::Image>),
    Selection(u64),
}

impl<S: Source> Browser<S> {
    pub(super) fn update_preview(self: &Rc<Self>) {
        let p = &self.previews;
        let generation = p.generation.get() + 1;
        p.generation.set(generation);
        p.ready.take();
        p.picture.set_paintable(gdk::Paintable::NONE);
        p.caption.set_text("");
        p.message.set_text("");
        if !self.preview.is_active() || !self.grid.is_mapped() || self.loading.get() {
            return;
        }
        let Some(obj) = self.selection.selected_item() else {
            return;
        };
        let row = entry::<S::Id>(&obj);
        p.caption.set_text(&row.name);
        if row.folder {
            p.message.set_text("Folder · Enter to open");
            return;
        }
        // Returning from the viewer should not cost a second NAS read.
        if let Some(viewer) = self.viewer.upgrade()
            && let Some(frame) = viewer
                .borrow()
                .cache
                .frames
                .get(&self.source.viewer_key(&row.id))
        {
            p.picture
                .set_paintable(Some(&texture_for_rotation(frame, 0)));
            return;
        }
        let id = row.id.clone();
        // Skip intermediate selections while the user holds an arrow key.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(160), move || {
            if let Some(b) = weak.upgrade()
                && b.previews.generation.get() == generation
            {
                b.previews.message.set_text("Loading…");
                b.previews.ready.replace(Some(id));
                b.load_visible();
            }
        });
    }

    pub(super) fn watch_viewport(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.scroll.vadjustment().connect_value_changed(move |_| {
            if let Some(b) = weak.upgrade() {
                b.schedule_previews();
            }
        });
        let weak = Rc::downgrade(self);
        self.scroll.vadjustment().connect_changed(move |_| {
            if let Some(b) = weak.upgrade() {
                b.schedule_previews();
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_map(move |_| {
            if let Some(b) = weak.upgrade() {
                b.schedule_previews();
                b.update_preview();
            }
        });
        let weak = Rc::downgrade(self);
        self.grid.connect_unmap(move |_| {
            if let Some(b) = weak.upgrade() {
                b.update_preview();
            }
        });
        let weak = Rc::downgrade(self);
        self.selection.connect_selected_item_notify(move |_| {
            if let Some(b) = weak.upgrade()
                && !b.loading.get()
            {
                if b.preview.is_active() {
                    b.update_preview();
                }
                if b.map_button.is_active() {
                    b.map_selection();
                }
            }
        });
    }

    // Coalesce binds and scroll events until GTK has laid out the new cells.
    pub(super) fn schedule_previews(self: &Rc<Self>) {
        if !self.thumbnail_grid() || self.previews.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(60), move || {
            if let Some(b) = weak.upgrade() {
                b.previews.scheduled.set(false);
                b.load_visible();
            }
        });
    }

    fn load_visible(self: &Rc<Self>) {
        let previews = &self.previews;
        // A slow provider must not block the first local preview on return.
        let remote = self.reader.borrow().is_some();
        let busy = if remote {
            &previews.remote_busy
        } else {
            &previews.busy
        };
        if busy.get()
            || (self.thumbnail_grid() && previews.scheduled.get())
            || !self.grid.is_mapped()
            || self.loading.get()
        {
            return;
        }
        let (target, id, edge) = if self.preview.is_active() {
            let Some(id) = previews.ready.take() else {
                return;
            };
            (
                Target::Selection(previews.generation.get()),
                id,
                PREVIEW_EDGE,
            )
        } else if self.thumbnail_grid() {
            let area = Rect::new(
                0.,
                0.,
                self.scroll.width() as f32,
                self.scroll.height() as f32,
            );
            let next = previews.pending.borrow().iter().find_map(|(cell, id)| {
                // Recycled, unmapped rows can still report their old allocation.
                if !cell.is_mapped() {
                    return None;
                }
                let bounds = cell.compute_bounds(&self.scroll)?;
                bounds.intersection(&area)?;
                Some((cell.downgrade(), id.clone()))
            });

            let Some((cell, id)) = next else { return };
            (Target::Tile(cell), id, EDGE)
        } else {
            return;
        };
        busy.set(true);
        let weak = Rc::downgrade(self);
        let source = self.source.clone();
        let reader = self.reader.borrow().clone();
        glib::spawn_future_local(async move {
            let key = id.clone();
            let result = gtk::gio::spawn_blocking(move || {
                if let Some(read) = reader {
                    let path = source.viewer_key(&key);
                    let bytes = read(&path, Rendition::Preview)?;
                    // Indexed previews are JPEG even for RAW originals.
                    let format = if source.is_gallery(&key) {
                        Path::new("preview.jpg")
                    } else {
                        &path
                    };
                    bytes_preview(format, &bytes, edge)
                } else {
                    source.thumbnail(&key, edge)
                }
            })
            .await;
            let Some(browser) = weak.upgrade() else {
                return;
            };
            let p = &browser.previews;
            if remote {
                p.remote_busy.set(false);
            } else {
                p.busy.set(false);
            }
            let texture = result
                .ok()
                .and_then(Result::ok)
                .map(|(width, height, pixels)| {
                    gdk::MemoryTexture::new(
                        width,
                        height,
                        gdk::MemoryFormat::R8g8b8a8,
                        &glib::Bytes::from_owned(pixels),
                        width as usize * 4,
                    )
                });
            match target {
                Target::Selection(generation) if generation == p.generation.get() => {
                    p.picture.set_paintable(texture.as_ref());
                    p.message.set_text(if texture.is_some() {
                        ""
                    } else {
                        "Preview unavailable"
                    });
                }
                Target::Tile(cell) => {
                    // GTK can recycle a cell while the worker is decoding.
                    if let Some(cell) = cell.upgrade()
                        && p.pending.borrow().get(&cell) == Some(&id)
                    {
                        p.pending.borrow_mut().remove(&cell);
                        if let Some(texture) = texture {
                            cell.set_pixel_size(EDGE);
                            cell.set_paintable(Some(&texture));
                        } else {
                            cell.set_icon_name(Some("image-missing-symbolic"));
                        }
                    }
                }
                _ => {}
            }
            browser.load_visible();
        });
    }
}
