//! The source supplies destinations. The sidebar only handles presentation
//! and sends the chosen ID through normal browser navigation.
use super::vault::Location;
use super::*;
use std::collections::BTreeMap;

pub(super) fn filesystem() -> Vec<Section<Location>> {
    use glib::UserDirectory::*;
    let mut shortcuts = vec![Place {
        name: "Home".into(),
        icon: "user-home-symbolic",
        location: Location::Local(glib::home_dir()),
    }];
    for (kind, name, icon) in [
        (Pictures, "Pictures", "folder-pictures-symbolic"),
        (Downloads, "Downloads", "folder-download-symbolic"),
        (Desktop, "Desktop", "user-desktop-symbolic"),
        (Documents, "Documents", "folder-documents-symbolic"),
    ] {
        if let Some(location) = glib::user_special_dir(kind)
            && !shortcuts
                .iter()
                .any(|p| matches!(&p.location, Location::Local(path) if *path == location))
        {
            shortcuts.push(Place {
                name: name.into(),
                icon,
                location: Location::Local(location),
            });
        }
    }

    let mut devices = vec![Place {
        name: "File System".into(),
        icon: "drive-harddisk-system-symbolic",
        location: Location::Local("/".into()),
    }];
    let mut network = Vec::new();
    // Desktop volume monitors may omit system mounts, including fstab NAS
    // shares. Read the kernel's mount table without touching the shares.
    let table = std::fs::read("/proc/self/mounts").unwrap_or_default();
    let mut mounts = network_mounts(&table);
    for mount in gio::VolumeMonitor::get().mounts() {
        if mount.is_shadowed() {
            continue;
        }
        let root = mount.root();
        // The local viewer needs a usable path, including GVfs FUSE paths.
        let Some(path) = root.path() else { continue };
        if path == Path::new("/")
            || shortcuts
                .iter()
                .any(|p| matches!(&p.location, Location::Local(dir) if *dir == path))
        {
            continue;
        }
        let remote = !root.is_native() || mounts.contains_key(&path);
        mounts.insert(path, (mount.name().into(), remote));
    }
    for (location, (name, remote)) in mounts {
        let (group, icon) = if remote {
            (&mut network, "folder-remote-symbolic")
        } else {
            (&mut devices, "drive-harddisk-symbolic")
        };
        group.push(Place {
            name,
            icon,
            location: Location::Local(location),
        });
    }
    vec![
        Section {
            title: "Places",
            places: shortcuts,
            empty: "",
        },
        Section {
            title: "Devices",
            places: devices,
            empty: "",
        },
        Section {
            title: "Network",
            places: network,
            empty: "No mounted shares. Mount a share in Files, then press F5.",
        },
    ]
}

fn network_mounts(table: &[u8]) -> BTreeMap<PathBuf, (String, bool)> {
    use std::os::unix::ffi::OsStringExt;
    let mut shares = BTreeMap::new();
    for line in table.split(|&b| b == b'\n') {
        let mut fields = line.split(|&b| b == b' ');
        let (_, Some(path), Some(kind)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if !matches!(
            kind,
            b"nfs" | b"nfs4" | b"cifs" | b"smb3" | b"fuse.sshfs" | b"davfs" | b"fuse.davfs"
        ) {
            continue;
        }
        // /proc escapes whitespace and backslashes as octal, even for
        // non-UTF8 paths. Keep the original bytes for navigation.
        let mut bytes = Vec::with_capacity(path.len());
        let mut rest = path;
        while let Some((&byte, tail)) = rest.split_first() {
            if let [
                b'\\',
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                more @ ..,
            ] = rest
            {
                bytes.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                rest = more;
            } else {
                bytes.push(byte);
                rest = tail;
            }
        }
        let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
        if let Some(name) = path.file_name() {
            let label = name.to_string_lossy().into_owned();
            shares.insert(path, (label, true));
        }
    }
    shares
}

pub(super) struct Sidebar<I> {
    pub toggle: gtk::ToggleButton,
    pub scroll: gtk::ScrolledWindow,
    discovered: RefCell<Option<Section<I>>>,
    collections: RefCell<Vec<String>>,
    collection_request: Cell<u64>,
    discovering: Cell<bool>,
    buttons: RefCell<Vec<(I, gtk::Button)>>,
    groups: RefCell<BTreeMap<&'static str, gtk::Expander>>,
}

impl<I: Eq> Sidebar<I> {
    pub fn new() -> Self {
        let toggle = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-symbolic")
            .tooltip_text("Toggle places (F9)")
            .active(true)
            .build();
        toggle.add_css_class("flat");
        let scroll = gtk::ScrolledWindow::builder()
            .width_request(218)
            .hexpand(false)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        scroll.add_css_class("biv-places");
        Self {
            toggle,
            scroll,
            discovered: Default::default(),
            collections: Default::default(),
            collection_request: Cell::new(0),
            discovering: Cell::new(false),
            buttons: Default::default(),
            groups: Default::default(),
        }
    }

    pub fn highlight(&self, location: &I) {
        for (id, button) in self.buttons.borrow().iter() {
            if id == location {
                button.add_css_class("current");
            } else {
                button.remove_css_class("current");
            }
        }
    }

    pub fn focus(&self) {
        self.toggle.set_active(true);
        let buttons = self.buttons.borrow();
        let visible = || buttons.iter().filter(|(_, b)| b.is_mapped());
        if let Some((_, button)) = visible()
            .find(|(_, b)| b.has_css_class("current"))
            .or_else(|| visible().next())
        {
            button.grab_focus();
        } else {
            self.scroll.child_focus(gtk::DirectionType::TabForward);
        }
    }
}

fn label(icon: &str, text: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(
        &gtk::Label::builder()
            .label(text)
            .xalign(0.)
            .hexpand(true)
            .single_line_mode(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    row
}

impl<S: Source> Browser<S> {
    pub(super) fn watch_mounts(self: &Rc<Self>) {
        let monitor = gio::VolumeMonitor::get();
        let weak = Rc::downgrade(self);
        let refresh = move |_: &gio::VolumeMonitor, _: &gio::Mount| {
            if let Some(b) = weak.upgrade() {
                b.refresh_places();
            }
        };
        let handlers = RefCell::new(vec![
            monitor.connect_mount_added(refresh.clone()),
            monitor.connect_mount_removed(refresh.clone()),
            monitor.connect_mount_changed(refresh),
        ]);
        // The volume monitor is shared by all embedded and standalone windows.
        self.sidebar.scroll.connect_destroy(move |_| {
            for handler in handlers.take() {
                monitor.disconnect(handler);
            }
        });
    }

    pub(super) fn discover_places(self: &Rc<Self>) {
        self.discover_collections();
        let Some(discover) = self.source.discover() else {
            return;
        };
        if self.sidebar.discovering.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let section = gio::spawn_blocking(discover).await.ok().flatten();
            let Some(b) = weak.upgrade() else { return };
            b.sidebar.discovering.set(false);
            let had_section = b.sidebar.discovered.replace(section).is_some();
            if had_section || b.sidebar.discovered.borrow().is_some() {
                b.refresh_places();
            }
        });
    }

    pub(super) fn discover_collections(self: &Rc<Self>) {
        if self.source.gallery("").is_none() {
            return;
        }
        let request = self.sidebar.collection_request.get() + 1;
        self.sidebar.collection_request.set(request);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(Ok(names)) = gio::spawn_blocking(gallery::saved_names).await else {
                return;
            };
            let Some(b) = weak.upgrade() else { return };
            if request == b.sidebar.collection_request.get()
                && *b.sidebar.collections.borrow() != names
            {
                b.sidebar.collections.replace(names);
                b.refresh_places();
            }
        });
    }

    pub(super) fn refresh_places(self: &Rc<Self>) {
        let mut sections = self.source.places();
        let sidebar = &self.sidebar;
        if let Some(group) = sections
            .iter_mut()
            .find(|group| group.title == "Collections")
        {
            for name in sidebar.collections.borrow().iter() {
                if let Some(location) = self.source.gallery(name) {
                    group.places.push(Place {
                        name: name.clone(),
                        icon: "folder-pictures-symbolic",
                        location,
                    });
                }
            }
        }
        let visible = !sections.is_empty() || self.panel.is_some();
        sidebar.toggle.set_visible(visible);
        sidebar
            .scroll
            .set_visible(visible && sidebar.toggle.is_active());
        if !visible {
            return;
        }
        let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
        body.set_margin_top(12);
        body.set_margin_bottom(12);
        body.set_margin_start(8);
        body.set_margin_end(8);
        if let Some(panel) = &self.panel {
            if let Some(old) = panel.widget.parent().and_downcast::<gtk::Box>() {
                old.remove(&panel.widget);
            }
            body.append(&panel.widget);
        }
        let mut buttons = Vec::new();
        let old = sidebar.groups.take();
        let discovered = sidebar.discovered.borrow();
        for group in sections.iter().chain(discovered.iter()) {
            let header = gtk::Label::new(Some(group.title));
            header.add_css_class("biv-section");
            let items = gtk::Box::new(gtk::Orientation::Vertical, 2);
            items.set_margin_top(6);
            let section = gtk::Expander::builder()
                .label_widget(&header)
                .expanded(old.get(group.title).is_none_or(|s| s.is_expanded()))
                .child(&items)
                .build();
            if group.places.is_empty() {
                let hint = gtk::Label::new(Some(group.empty));
                hint.add_css_class("dim-label");
                hint.set_wrap(true);
                hint.set_max_width_chars(18);
                hint.set_margin_start(12);
                items.append(&hint);
            }
            for place in &group.places {
                let button = gtk::Button::builder()
                    .child(&label(place.icon, &place.name))
                    .tooltip_text(&place.name)
                    .build();
                button.add_css_class("flat");
                let weak = Rc::downgrade(self);
                let location = place.location.clone();
                button.connect_clicked(move |_| {
                    if let Some(b) = weak.upgrade() {
                        b.go_to_place(location.clone());
                    }
                });
                items.append(&button);
                buttons.push((place.location.clone(), button));
            }
            if group.title == "Collections" {
                for (text, icon, action) in [
                    (
                        "Add folder…",
                        "list-add-symbolic",
                        Self::add_folder as fn(&Rc<Self>),
                    ),
                    (
                        "Manage collections…",
                        "preferences-system-symbolic",
                        Self::manage,
                    ),
                ] {
                    let button = gtk::Button::builder()
                        .child(&label(icon, text))
                        .tooltip_text(text)
                        .build();
                    button.add_css_class("flat");
                    let weak = Rc::downgrade(self);
                    button.connect_clicked(move |_| {
                        if let Some(b) = weak.upgrade() {
                            action(&b)
                        }
                    });
                    items.append(&button);
                }
            }
            body.append(&section);
            sidebar.groups.borrow_mut().insert(group.title, section);
        }
        sidebar.buttons.replace(buttons);
        sidebar.scroll.set_child(Some(&body));
        sidebar.highlight(&self.history.borrow().current.location);
    }

    fn go_to_place(self: &Rc<Self>, location: S::Id) {
        if self.history.borrow().current.location == location {
            self.focus_grid();
        } else {
            self.navigate(Travel::New, Visit::new(location, None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_shares_use_mount_points_without_contacting_servers() {
        let table = br"/dev/sda / ext4 rw 0 0
//nas/photos /mnt/Family\040photos cifs rw 0 0
server:/a /mnt/archive nfs4 ro 0 0
user@host:/home /mnt/remote\134files fuse.sshfs rw 0 0
//nas/photos /mnt/Family\040photos cifs rw 0 0
";
        let mounts = network_mounts(table);
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[Path::new("/mnt/Family photos")].0, "Family photos");
        assert!(mounts.contains_key(Path::new("/mnt/archive")));
        assert!(mounts.contains_key(Path::new(r"/mnt/remote\files")));
    }
}
