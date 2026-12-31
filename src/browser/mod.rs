//! In-window, keyboard-first browser. The viewer owns the browser through
//! the show callback. Widget signals and background work hold weak references.
mod gallery;
mod header;
mod map;
mod model;
mod places;
mod thumbnails;
pub(crate) mod tools;
pub(crate) mod tree;
mod vault;
use tools::{BrowserImage, Tools};

use super::*;
use gtk::gio;
use model::*;
use std::rc::Weak;

pub(super) fn images_in(directory: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(list_files(directory, std::convert::identity)?
        .entries
        .into_iter()
        .filter(|entry| !entry.folder)
        .map(|entry| entry.id)
        .collect())
}

type Show = Rc<dyn Fn(bool)>;

// Direct file launches pay for the browser only on first use, which may
// come after paging through several images.
pub(super) fn launcher(
    viewer: &Rc<RefCell<Viewer>>,
    stack: &gtk::Stack,
    start: Option<(PathBuf, Option<PathBuf>)>,
    options: tree::Options,
    standalone: bool,
) -> Show {
    let viewer = Rc::downgrade(viewer);
    let stack = stack.downgrade();
    let browser = std::cell::OnceCell::new();
    Rc::new(move |search| {
        let (Some(viewer), Some(stack)) = (viewer.upgrade(), stack.upgrade()) else {
            return;
        };
        let show = browser.get_or_init(|| {
            let v = viewer.borrow();
            if let Some(tree) = &options.tree {
                Browser::mount(
                    tree::Tree(tree.clone()),
                    Visit::new(start.as_ref().unwrap().0.clone(), None),
                    &viewer,
                    &stack,
                    options.panel.clone(),
                )
            } else if v.collection {
                Browser::mount(
                    Collection(v.paths.clone()),
                    Visit::new(0, Some(v.index)),
                    &viewer,
                    &stack,
                    None,
                )
            } else {
                let (location, selected) = start.clone().unwrap_or_else(|| {
                    let path = v.current_path();
                    (path.parent().unwrap().to_owned(), Some(path.to_owned()))
                });
                Browser::mount(
                    vault::Desktop {
                        standalone: standalone && options.panel.is_none(),
                    },
                    Visit::new(
                        vault::Location::Local(location),
                        selected.map(vault::Location::Local),
                    ),
                    &viewer,
                    &stack,
                    options.panel.clone(),
                )
            }
        });
        show(search);
    })
}

struct Browser<S: Source> {
    source: Arc<S>,
    sidebar: places::Sidebar<S::Id>,
    panel: Option<BrowserPanel>,
    viewer: Weak<RefCell<Viewer>>,
    stack: glib::WeakRef<gtk::Stack>,
    history: RefCell<History<S::Id>>,
    reader: RefCell<Option<RemoteReader>>,
    parent: RefCell<Option<S::Id>>,
    loading: Cell<bool>,
    rows: gio::ListStore,
    tools: Tools,
    filter: gtk::CustomFilter,
    selection: gtk::SingleSelection,
    grid: gtk::GridView,
    scroll: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    trail: gtk::Box,
    title: gtk::Label,
    status: gtk::Label,
    empty: gtk::Box,
    empty_label: gtk::Label,
    empty_add: gtk::Button,
    source_bar: gtk::Box,
    source_label: gtk::Label,
    back: gtk::Button,
    forward: gtk::Button,
    up: gtk::Button,
    local_view: RefCell<Option<gtk::ToggleButton>>,
    list: gtk::ToggleButton,
    preview: gtk::ToggleButton,
    tiles: gtk::ToggleButton,
    split: gtk::Paned,
    preview_list_width: Cell<Option<i32>>,
    map_fraction: Cell<f64>,
    map_button: gtk::ToggleButton,
    map: RefCell<Option<Rc<map::Panel>>>,
    previews: thumbnails::Previews<S::Id>,
}

fn button(icon: &str, hint: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .focus_on_click(false)
        .tooltip_text(hint)
        .build();
    button.add_css_class("flat");
    button
}

fn entry<I: 'static>(obj: &glib::Object) -> std::cell::Ref<'_, Entry<I>> {
    obj.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow()
}

impl<S: Source> Browser<S> {
    fn mount(
        source: S,
        initial: Visit<S::Id>,
        viewer: &Rc<RefCell<Viewer>>,
        stack: &gtk::Stack,
        panel: Option<BrowserPanel>,
    ) -> Show {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let bar = header::Header::new();
        let trail = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        trail.add_css_class("biv-trail");
        let back = button("go-previous-symbolic", "Back (Alt+Left)");
        let forward = button("go-next-symbolic", "Forward (Alt+Right)");
        let up = button("go-up-symbolic", "Parent folder (Backspace)");
        let title = gtk::Label::builder()
            .max_width_chars(24)
            .margin_start(6)
            .margin_end(6)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        title.add_css_class("heading");
        bar.center.append(&trail);
        bar.center.append(&title);
        // Keep the current folder legible when there is only room for one name.
        viewer
            .borrow()
            .window
            .bind_property("default-width", &trail, "visible")
            .transform_to(|_, width: i32| Some(width >= 850 || width <= 0))
            .sync_create()
            .build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text(S::SEARCH_HINT)
            .width_chars(28)
            .build();
        let search_bar = gtk::SearchBar::builder().child(&search).build();
        search_bar.connect_entry(&search);
        let find = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text(format!("{} (Ctrl+F)", S::SEARCH_HINT))
            .build();
        find.add_css_class("flat");
        find.bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();
        let views = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        views.add_css_class("linked");
        views.set_visible(S::HAS_THUMBNAILS);
        let view = |icon: &str| gtk::ToggleButton::builder().icon_name(icon).build();
        let list = view("view-list-symbolic");
        let preview = view("sidebar-show-symbolic");
        let tiles = view("view-grid-symbolic");
        preview.set_group(Some(&list));
        tiles.set_group(Some(&list));
        list.set_tooltip_text(Some("File names only"));
        preview.set_tooltip_text(Some("Preview the selected image (P)"));
        tiles.set_tooltip_text(Some("Browse thumbnail tiles (T)"));
        views.append(&list);
        views.append(&preview);
        views.append(&tiles);
        let map_button = view("mark-location-symbolic");
        map_button.set_group(Some(&list));
        map_button.set_tooltip_text(Some("Photo map (M)"));
        map_button.set_visible(false);
        map_button.set_focus_on_click(false);
        views.append(&map_button);
        if S::HAS_THUMBNAILS && !viewer.borrow().paths.is_empty() {
            preview.set_active(true);
        } else {
            list.set_active(true);
        }
        let close = button("window-close-symbolic", "Close browser (Esc)");
        let sidebar = places::Sidebar::new();
        // Keep keyboard navigation in the browser after toolbar clicks.
        for control in [&sidebar.toggle, &find, &list, &preview, &tiles] {
            control.set_focus_on_click(false);
        }
        bar.start.append(&sidebar.toggle);
        bar.start.append(&back);
        bar.start.append(&forward);
        bar.start.append(&up);
        let tools = Tools::default();
        if panel.is_some() {
            bar.end.append(&tools.bar);
        }
        bar.end.append(&find);
        bar.end.append(&views);
        bar.end.append(&close);
        bar.install(&body, &viewer.borrow().window);
        body.append(&search_bar);
        let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
        let query = Rc::new(RefCell::new(String::new()));
        let source = Arc::new(source);
        let filter = gtk::CustomFilter::new({
            let subset = tools.subset.clone();
            let source = source.clone();
            let query = query.clone();
            move |obj| {
                let q = query.borrow();
                let item = entry::<S::Id>(obj);
                if let Some(keys) = subset.borrow().as_ref()
                    && (item.folder || !keys.contains(&source.image(&item.id)))
                {
                    return false;
                }
                q.is_empty()
                    || item.name.to_lowercase().contains(q.as_str())
                    || item
                        .source_path
                        .as_ref()
                        .is_some_and(|path| path.to_lowercase().contains(q.as_str()))
                    || item
                        .keywords
                        .iter()
                        .any(|word| word.to_lowercase().contains(q.as_str()))
            }
        });
        let filtered = gtk::FilterListModel::new(Some(rows.clone()), Some(filter.clone()));
        let selection = gtk::SingleSelection::new(Some(filtered));
        let grid = gtk::GridView::builder()
            .model(&selection)
            .min_columns(1)
            .max_columns(1)
            .build();
        grid.add_css_class("biv-browser");
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&grid)
            .build();
        let status = gtk::Label::builder()
            .wrap(true)
            .margin_top(12)
            .margin_bottom(12)
            .build();

        let empty = gtk::Box::new(gtk::Orientation::Vertical, 12);
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        empty.set_visible(false);
        let icon = gtk::Image::from_icon_name("folder-pictures-symbolic");
        icon.set_pixel_size(54);
        icon.add_css_class("dim-label");
        let empty_label = gtk::Label::new(None);
        empty_label.add_css_class("heading");
        empty_label.set_wrap(true);
        empty_label.set_justify(gtk::Justification::Center);
        empty.append(&icon);
        empty.append(&empty_label);
        let empty_add = gtk::Button::with_label("Set up indexing…");
        empty_add.set_halign(gtk::Align::Center);
        empty_add.add_css_class("suggested-action");
        empty.append(&empty_add);
        let files = gtk::Overlay::new();
        files.set_width_request(280);
        files.set_child(Some(&scroll));
        files.add_overlay(&empty);
        let previews = thumbnails::Previews::default();
        let split = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&previews.pane)
            .end_child(&files)
            .resize_end_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .build();
        let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main.set_hexpand(true);
        main.append(&status);
        main.append(&split);
        let source_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        source_bar.add_css_class("toolbar");
        source_bar.set_visible(false);
        let source_label = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .hexpand(true)
            .margin_start(8)
            .xalign(0.)
            .build();
        let copy = button("edit-copy-symbolic", "Copy full path");
        let path = source_label.clone();
        copy.connect_clicked(move |button| button.clipboard().set_text(&path.text()));
        source_bar.append(&source_label);
        source_bar.append(&copy);
        main.append(&source_bar);
        let workspace = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        workspace.append(&sidebar.scroll);
        workspace.append(&main);
        body.append(&workspace);
        stack.add_named(&body, Some("browser"));

        let b = Rc::new(Self {
            source,
            tools,
            filter: filter.clone(),
            sidebar,
            panel,
            viewer: Rc::downgrade(viewer),
            stack: stack.downgrade(),
            history: RefCell::new(History::new(initial)),
            reader: RefCell::new(None),
            parent: RefCell::new(None),
            loading: Cell::new(false),
            rows,
            selection,
            grid,
            scroll,
            search,
            search_bar,
            trail,
            title,
            status,
            empty,
            empty_label,
            empty_add,
            source_bar,
            source_label,
            back,
            forward,
            up,
            local_view: Default::default(),
            list,
            preview,
            tiles,
            split,
            preview_list_width: Cell::new(None),
            map_fraction: Cell::new(0.5),
            map_button,
            map: Default::default(),
            previews,
        });
        b.refresh_places();
        b.discover_places();
        if !viewer.borrow().collection {
            b.watch_mounts();
        }
        b.set_layout();
        b.controls(&body, &close);
        let weak = Rc::downgrade(&b);
        b.selection.connect_selected_item_notify(move |selection| {
            let Some(b) = weak.upgrade() else { return };
            let path = selection
                .selected_item()
                .and_then(|item| entry::<S::Id>(&item).source_path.clone());
            b.source_bar.set_visible(path.is_some());
            b.source_label.set_text(path.as_deref().unwrap_or_default());
            b.source_label.set_tooltip_text(path.as_deref());
        });
        let weak = Rc::downgrade(&b);
        b.search_bar.connect_search_mode_enabled_notify(move |bar| {
            if !bar.is_search_mode()
                && let Some(b) = weak.upgrade()
                && !b.loading.get()
            {
                b.focus_grid();
            }
        });
        let weak = Rc::downgrade(&b);
        b.search.connect_changed(move |search| {
            query.replace(search.text().to_lowercase());
            if let Some(b) = weak.upgrade()
                && b.map_button.is_active()
            {
                b.tools.subset.take();
            }
            filter.changed(gtk::FilterChange::Different);
            if let Some(b) = weak.upgrade()
                && !b.loading.get()
            {
                b.empty_message();
                b.scroll_to_selection();
                b.map_listing();
            }
        });
        if S::HAS_THUMBNAILS {
            b.watch_viewport();
        }

        Rc::new(move |search| {
            let Some(stack) = b.stack.upgrade() else {
                return;
            };
            if let Some(viewer) = b.viewer.upgrade() {
                let v = viewer.borrow();
                if !v.paths.is_empty() {
                    close.set_icon_name("image-x-generic-symbolic");
                    close.set_tooltip_text(Some("Return to image"));
                } else if v.window.titlebar().is_some() {
                    close.set_label("Library");
                    close.set_tooltip_text(Some("Return to library (Esc)"));
                }
            }
            stack.set_visible_child_name("browser");
            let dirty = b
                .viewer
                .upgrade()
                .is_some_and(|v| v.borrow().browser_dirty.replace(false));
            if b.title.text().is_empty() {
                let initial = b.history.borrow().current.clone();
                b.navigate(Travel::Refresh, initial);
            } else if dirty {
                b.navigate(Travel::Refresh, b.snapshot());
            } else {
                b.focus_grid();
            }
            if search {
                b.find();
            }
        })
    }

    fn find(&self) {
        self.search_bar.set_search_mode(true);
        self.search.grab_focus();
        self.search.select_region(0, -1);
    }

    fn thumbnail_grid(&self) -> bool {
        self.tiles.is_active() || self.map_button.is_active()
    }

    fn set_layout(self: &Rc<Self>) {
        self.map_layout();
        self.previews.pane.set_visible(self.preview.is_active());
        self.update_preview();
        let tiles = self.thumbnail_grid();
        self.grid.set_max_columns(if tiles { 32 } else { 1 });
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, obj| {
            let row = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let cell = gtk::Box::new(
                if tiles {
                    gtk::Orientation::Vertical
                } else {
                    gtk::Orientation::Horizontal
                },
                8,
            );
            cell.set_margin_top(6);
            cell.set_margin_bottom(6);
            cell.set_margin_start(10);
            cell.set_margin_end(10);
            let icon = gtk::Image::new();
            if tiles {
                icon.set_size_request(thumbnails::EDGE, thumbnails::EDGE);
            } else {
                icon.set_pixel_size(22);
            }
            let label = gtk::Label::builder()
                .xalign(if tiles { 0.5 } else { 0. })
                .hexpand(true)
                // Let the thumbnail set the column width. The caption still
                // expands into the full width allocated to the tile.
                .max_width_chars(if tiles { 1 } else { -1 })
                .single_line_mode(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            if tiles {
                label.set_justify(gtk::Justification::Center);
            }
            cell.append(&icon);
            cell.append(&label);
            row.set_child(Some(&cell));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, obj| {
            let row = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let cell = row.child().unwrap();
            let icon = cell.first_child().and_downcast::<gtk::Image>().unwrap();
            let label = cell.last_child().and_downcast::<gtk::Label>().unwrap();
            let item = row.item().unwrap();
            let item = entry::<S::Id>(&item);
            if let Some(b) = weak.upgrade()
                && tiles
                && b.source.is_gallery(&item.id)
                && let Some(date) = item.keywords.first().filter(|d| !d.is_empty())
            {
                label.set_single_line_mode(false);
                // Pango counts lines per paragraph (filename and date).
                label.set_lines(1);
                label.set_text(&format!("{}\n{date}", item.name));
            } else {
                label.set_single_line_mode(true);
                label.set_lines(-1);
                label.set_text(&item.name);
            }
            let tip = if item.keywords.is_empty() {
                item.name.clone()
            } else {
                format!(
                    "{}\n{}",
                    item.source_path.as_deref().unwrap_or(&item.name),
                    item.keywords
                        .iter()
                        .map(String::as_str)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                )
            };
            cell.set_tooltip_text(Some(&tip));
            if tiles {
                icon.set_pixel_size(if item.folder { 96 } else { 32 });
            }
            icon.set_icon_name(Some(if item.folder {
                "folder"
            } else {
                "image-x-generic-symbolic"
            }));
            if tiles
                && !item.folder
                && let Some(b) = weak.upgrade()
            {
                b.previews
                    .pending
                    .borrow_mut()
                    .insert(icon, item.id.clone());
                b.schedule_previews();
            }
        });
        if tiles {
            let weak = Rc::downgrade(self);
            factory.connect_unbind(move |_, obj| {
                let row = obj.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(b) = weak.upgrade() {
                    let icon = row
                        .child()
                        .unwrap()
                        .first_child()
                        .and_downcast::<gtk::Image>()
                        .unwrap();
                    b.previews.pending.borrow_mut().remove(&icon);
                    icon.clear();
                }
            });
        }
        self.grid.set_factory(Some(&factory));
        self.focus_grid();
    }

    fn controls(self: &Rc<Self>, body: &gtk::Box, close: &gtk::Button) {
        let weak = Rc::downgrade(self);
        self.empty_add.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.add_folder();
            }
        });
        for (button, key) in [
            (&self.back, gdk::Key::Left),
            (&self.forward, gdk::Key::Right),
            (&self.up, gdk::Key::Up),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(b) = weak.upgrade() {
                    b.travel(key);
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.sidebar.toggle.connect_toggled(move |button| {
            if let Some(b) = weak.upgrade() {
                b.sidebar.scroll.set_visible(button.is_active());
                b.focus_grid();
            }
        });
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.dismiss();
            }
        });
        for button in [&self.list, &self.preview, &self.tiles, &self.map_button] {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if button.is_active()
                    && let Some(b) = weak.upgrade()
                {
                    b.set_layout();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.grid.connect_activate(move |_, i| {
            if let Some(b) = weak.upgrade() {
                b.open(i);
            }
        });
        let open_preview = gtk::GestureClick::new();
        open_preview.set_button(gdk::BUTTON_PRIMARY);
        let weak = Rc::downgrade(self);
        open_preview.connect_pressed(move |_, count, _, _| {
            if count == 2
                && let Some(b) = weak.upgrade()
            {
                b.open(b.selection.selected());
            }
        });
        self.previews.pane.add_controller(open_preview);
        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(b) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let typing = b.search.focus_child().is_some() || b.search.has_focus();
            let alt = state.contains(gdk::ModifierType::ALT_MASK);
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            use gdk::Key;
            match key {
                Key::m | Key::M if !typing && b.map_button.is_visible() && !b.loading.get() => {
                    if b.map_button.is_active() {
                        b.tiles.set_active(true)
                    } else {
                        b.map_button.set_active(true)
                    }
                }
                _ if !typing && b.map_button.is_active() && b.map_key(key) => {}
                Key::g | Key::G if !typing && b.source.gallery("").is_some() => b.show_gallery(""),
                Key::F9 if b.sidebar.toggle.is_visible() => {
                    b.sidebar.toggle.set_active(!b.sidebar.toggle.is_active());
                }
                Key::F6 if b.sidebar.toggle.is_visible() => {
                    if b.sidebar.scroll.focus_child().is_some() {
                        b.focus_grid();
                    } else {
                        b.sidebar.focus();
                    }
                }
                Key::Escape if b.sidebar.scroll.focus_child().is_some() => b.focus_grid(),
                Key::Escape if b.search_bar.is_search_mode() => {
                    b.search_bar.set_search_mode(false);
                    b.search.set_text("");
                    b.focus_grid();
                }
                Key::Left | Key::Right | Key::Up if alt => b.travel(key),
                Key::Up | Key::Down if typing => b.focus_grid(),
                Key::Return | Key::KP_Enter if typing => b.open(b.selection.selected()),
                Key::f | Key::F if ctrl => {
                    b.find();
                }
                _ if typing => return glib::Propagation::Proceed,
                Key::slash | Key::l | Key::L => {
                    b.find();
                }
                Key::BackSpace => b.travel(Key::Up),
                Key::F5 => {
                    b.refresh_places();
                    b.discover_places();
                    b.navigate(Travel::Refresh, b.snapshot());
                }
                Key::p | Key::P if S::HAS_THUMBNAILS => b.toggle_view(&b.preview),
                Key::t | Key::T if S::HAS_THUMBNAILS => b.toggle_view(&b.tiles),
                Key::h | Key::H => {
                    if let Some(v) = b.viewer.upgrade() {
                        show_help(&v.borrow().window);
                    }
                }
                Key::q | Key::Escape => {
                    if let Some(v) = b.viewer.upgrade() {
                        let v = v.borrow();
                        // Escape can leave a folder launch, but never reopen an image.
                        if key == Key::q || v.paths.is_empty() {
                            (v.leave)();
                        }
                    }
                }
                Key::f | Key::F => {
                    if let Some(v) = b.viewer.upgrade() {
                        v.borrow().toggle_fullscreen();
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        body.add_controller(keys);
    }

    fn toggle_view(&self, button: &gtk::ToggleButton) {
        if button.is_active() {
            self.list.set_active(true);
        } else {
            button.set_active(true);
        }
    }

    fn snapshot(&self) -> Visit<S::Id> {
        Visit {
            location: self.history.borrow().current.location.clone(),
            selected: self
                .selection
                .selected_item()
                .map(|o| entry::<S::Id>(&o).id.clone()),
            query: self.search.text().into(),
        }
    }

    fn travel(self: &Rc<Self>, key: gdk::Key) {
        let (travel, next) = {
            let h = self.history.borrow();
            match key {
                gdk::Key::Left => (Travel::Back, h.back.last().cloned()),
                gdk::Key::Right => (Travel::Forward, h.forward.last().cloned()),
                _ => (
                    Travel::New,
                    self.parent
                        .borrow()
                        .clone()
                        .map(|id| Visit::new(id, Some(h.current.location.clone()))),
                ),
            }
        };
        if let Some(next) = next {
            self.navigate(travel, next);
        }
    }

    fn navigate(self: &Rc<Self>, travel: Travel, next: Visit<S::Id>) {
        self.navigate_with_notice(travel, next, None);
    }

    fn navigate_with_notice(
        self: &Rc<Self>,
        travel: Travel,
        next: Visit<S::Id>,
        notice: Option<&'static str>,
    ) {
        if self.loading.replace(true) {
            return;
        }
        let fallback = match travel {
            Travel::Refresh if self.selection.selected() != gtk::INVALID_LIST_POSITION => {
                self.selection.selected()
            }
            _ => 0,
        };
        let old = self.snapshot();
        self.history.borrow_mut().current = old;
        self.update_preview();
        self.message("Loading…");
        self.grid.set_sensitive(false);
        let source = self.source.clone();
        let location = next.location.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || source.list(&location)).await;
            let Some(b) = weak.upgrade() else { return };
            let typing = matches!(travel, Travel::Refresh) && b.search.focus_child().is_some();
            match result.unwrap_or_else(|_| Err("Could not list this location".into())) {
                Ok(listing) => {
                    b.location(&next.location, &listing.title);
                    let (was_remote, was_gallery) = {
                        let h = b.history.borrow();
                        let id = &h.current.location;
                        (b.source.is_remote(id), b.source.is_gallery(id))
                    };
                    let remote = b.source.is_remote(&next.location);
                    let gallery = b.source.is_gallery(&next.location);
                    b.map_button.set_visible(gallery);
                    if (was_remote, was_gallery) != (remote, gallery) {
                        if !was_remote && !was_gallery {
                            let active = [&b.list, &b.preview, &b.tiles]
                                .into_iter()
                                .find(|v| v.is_active());
                            b.local_view.replace(active.cloned());
                        }
                        if gallery {
                            b.tiles.set_active(true);
                            b.search
                                .set_placeholder_text(Some("Find by name, date, camera or tag"));
                        } else if remote {
                            b.list.set_active(true);
                            b.search.set_placeholder_text(Some("Find by name or tag"));
                        } else {
                            if let Some(view) = b.local_view.take() {
                                view.set_active(true)
                            }
                            b.search.set_placeholder_text(Some(S::SEARCH_HINT));
                        }
                    }
                    b.reader.replace(listing.reader);
                    b.tools.subset.take();
                    b.up.set_sensitive(listing.parent.is_some());
                    b.parent.replace(listing.parent);
                    if !typing {
                        b.search_bar.set_search_mode(!next.query.is_empty());
                        b.search.set_text(&next.query);
                    }
                    let items: Vec<_> = listing
                        .entries
                        .into_iter()
                        .map(glib::BoxedAnyObject::new)
                        .collect();
                    b.rows.splice(0, b.rows.n_items(), &items);
                    let count = b.selection.n_items();
                    if count > 0 {
                        let selected = next.selected.as_ref().and_then(|id| {
                            (0..count)
                                .find(|&i| entry::<S::Id>(&b.selection.item(i).unwrap()).id == *id)
                        });
                        b.selection
                            .set_selected(selected.unwrap_or_else(|| fallback.min(count - 1)));
                    }
                    b.sidebar.highlight(&next.location);
                    b.folder_tools(&next.location);
                    b.history.borrow_mut().commit(travel, next);
                    b.map_listing();
                    b.empty_message();
                    if let Some(notice) = notice {
                        b.status.set_text(notice);
                        b.status.set_visible(true);
                    }
                }
                Err(error) => {
                    // Don't strand Back inside an offline bucket. Commit the
                    // jump only if the previous native directory still lists.
                    if matches!(travel, Travel::Back) && b.source.is_remote(&next.location) {
                        let local = b
                            .history
                            .borrow()
                            .back
                            .iter()
                            .rev()
                            .find(|v| !b.source.is_remote(&v.location))
                            .cloned();
                        if let Some(local) = local {
                            b.loading.set(false);
                            b.navigate(Travel::Back, local);
                            return;
                        }
                    }
                    b.message(&error);
                }
            }
            b.back.set_sensitive(!b.history.borrow().back.is_empty());
            b.forward
                .set_sensitive(!b.history.borrow().forward.is_empty());
            b.grid.set_sensitive(true);
            b.loading.set(false);
            b.update_preview();
            if typing {
                b.scroll_to_selection();
            } else {
                b.focus_grid();
            }
        });
    }

    fn message(&self, text: &str) {
        self.empty.set_visible(false);
        self.status.set_text(text);
        self.status.set_visible(!text.is_empty());
    }

    fn empty_message(&self) {
        self.message("");
        if self.selection.n_items() == 0 {
            let gallery = self.rows.n_items() == 0
                && self
                    .source
                    .is_gallery(&self.history.borrow().current.location);
            self.empty_add.set_visible(gallery);
            self.empty_label.set_text(if gallery {
                "Add a folder to see photos here"
            } else if self.rows.n_items() == 0 {
                "No folders or supported images"
            } else {
                "No matches"
            });
            self.empty.set_visible(true);
        }
    }

    fn scroll_to_selection(&self) {
        if self.selection.selected() != gtk::INVALID_LIST_POSITION {
            self.grid.scroll_to(
                self.selection.selected(),
                gtk::ListScrollFlags::empty(),
                None,
            );
        }
    }

    fn focus_grid(&self) {
        self.grid.grab_focus();
        if self.selection.selected() != gtk::INVALID_LIST_POSITION {
            self.grid
                .scroll_to(self.selection.selected(), gtk::ListScrollFlags::FOCUS, None);
            // A new layout can change the number and height of the columns.
            // Recheck visibility once GTK has allocated the new cells.
            let selection = self.selection.clone();
            let first = Cell::new(true);
            self.grid.add_tick_callback(move |grid, _| {
                if first.replace(false) {
                    return glib::ControlFlow::Continue;
                }
                if selection.selected() != gtk::INVALID_LIST_POSITION {
                    grid.scroll_to(selection.selected(), gtk::ListScrollFlags::empty(), None);
                }
                glib::ControlFlow::Break
            });
        }
    }

    fn open(self: &Rc<Self>, position: u32) {
        if self.loading.get() {
            return;
        }
        let Some(obj) = self.selection.item(position) else {
            return;
        };
        self.selection.set_selected(position);
        let chosen = entry::<S::Id>(&obj);
        if chosen.folder {
            self.navigate(Travel::New, Visit::new(chosen.id.clone(), None));
            return;
        }
        let Some(viewer) = self.viewer.upgrade() else {
            return;
        };
        let mut paths = Vec::new();
        let mut sources = Vec::new();
        let mut index = 0;
        // Plain text searches locate an image in the full folder. A host
        // selection is a collection in its own right.
        let sequence: &gio::ListModel = if self.tools.subset.borrow().is_some()
            || self
                .source
                .is_gallery(&self.history.borrow().current.location)
        {
            self.selection.upcast_ref()
        } else {
            self.rows.upcast_ref()
        };
        for obj in sequence.iter::<glib::Object>().flatten() {
            let row = entry::<S::Id>(&obj);
            if !row.folder {
                if row.id == chosen.id {
                    index = paths.len();
                }
                paths.push(self.source.viewer_key(&row.id));
                if let Some(path) = &row.source_path {
                    sources.push(path.clone());
                }
            }
        }
        let result =
            viewer
                .borrow_mut()
                .open_selection(paths, sources, index, self.reader.borrow().clone());
        match result {
            Ok(()) => self.dismiss(),
            Err(message) => self.message(&message),
        }
    }

    fn dismiss(&self) {
        let Some(viewer) = self.viewer.upgrade() else {
            return;
        };
        let v = viewer.borrow();
        if v.paths.is_empty() {
            (v.leave)();
        } else if let Some(stack) = self.stack.upgrade() {
            stack.set_visible_child_name("viewer");
            let page = stack.visible_child().unwrap();
            page.grab_focus();
            // GridView can clear focus as it finishes a double-click activation.
            // Restore it once the pointer event has finished dispatching.
            let page = page.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(page) = page.upgrade()
                    && page.is_mapped()
                    && !page.has_focus()
                    && page.focus_child().is_none()
                {
                    page.grab_focus();
                }
            });
        }
    }
}
