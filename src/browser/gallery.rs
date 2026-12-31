//! Only the optional helper opens SQLite. Sidebar discovery reads saved names
//! on a worker and never scans a photo folder.
use super::*;
use std::{ffi::OsStr, process::Command};

pub(super) const MISSING: &str =
    "Collection helper unavailable. Build with just gallery or install biv-index beside biv.";

pub(super) fn helper() -> Result<PathBuf, String> {
    env::var_os("BIV_INDEX_HELPER")
        .map(PathBuf::from)
        .or_else(|| {
            env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("biv-index"))
        })
        .ok_or_else(|| MISSING.to_owned())
}

pub(super) enum Target {
    Folder(String),
    Vault(String, String, String),
}

fn query(command: &[&str]) -> Result<String, String> {
    let out = Command::new(helper()?)
        .args(command)
        .output()
        .map_err(|_| MISSING.to_owned())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    String::from_utf8(out.stdout).map_err(|_| "Invalid index response".into())
}

pub(super) fn saved_names() -> Result<Vec<String>, String> {
    let base = env::var_os("BIV_INDEX_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::user_data_dir().join("biv"));
    if !base.join("collections.sqlite").exists() && !base.join("index-dir").exists() {
        return Ok(Vec::new());
    }
    Ok(query(&["names"])?.lines().map(str::to_owned).collect())
}

fn note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(58)
        .build()
}

fn heading(text: &str) -> gtk::Label {
    let label = note(text);
    label.add_css_class("heading");
    label
}

fn folder_picker(parent: &gtk::Window, title: &str, chosen: impl FnOnce(String) + 'static) {
    let picker = gtk::FileDialog::builder().title(title).modal(true).build();
    let window = parent.clone();
    picker.select_folder(Some(parent), gio::Cancellable::NONE, move |result| {
        let error = match result {
            Ok(file) => match file
                .path()
                .and_then(|path| path.into_os_string().into_string().ok())
            {
                Some(path) => return chosen(path),
                None => "Choose a mounted folder with a UTF-8 path.".to_owned(),
            },
            Err(e)
                if e.matches(gtk::DialogError::Dismissed)
                    || e.matches(gtk::DialogError::Cancelled) =>
            {
                return;
            }
            Err(e) => e.to_string(),
        };
        gtk::AlertDialog::builder()
            .message("Could not select folder")
            .detail(error)
            .build()
            .show(Some(&window));
    });
}

fn dialog(window: &gtk::ApplicationWindow, title: &str) -> (gtk::Window, gtk::Box) {
    let dialog = gtk::Window::builder()
        .title(title)
        .transient_for(window)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(500)
        .build();
    dialog.set_titlebar(Some(&gtk::HeaderBar::new()));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    dialog.set_child(Some(&body));
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(20);
    body.set_margin_end(20);
    let keys = gtk::EventControllerKey::new();
    let weak = dialog.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(dialog) = weak.upgrade()
        {
            dialog.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    dialog.add_controller(keys);
    (dialog, body)
}

fn actions(
    d: &gtk::Window,
    body: &gtk::Box,
    cancel: &str,
    accept: Option<&str>,
) -> Option<gtk::Button> {
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    body.append(&buttons);
    let close = gtk::Button::with_label(cancel);
    buttons.append(&close);
    let weak = d.downgrade();
    close.connect_clicked(move |_| {
        if let Some(d) = weak.upgrade() {
            d.close()
        }
    });
    accept.map(|text| {
        let button = gtk::Button::with_label(text);
        buttons.append(&button);
        button
    })
}

impl<S: Source> Browser<S> {
    pub(super) fn show_gallery(self: &Rc<Self>, name: &str) {
        if let Some(location) = self.source.gallery(name) {
            if location == self.history.borrow().current.location {
                self.navigate(Travel::Refresh, self.snapshot());
            } else {
                self.navigate(Travel::New, Visit::new(location, None));
            }
        }
    }

    pub(super) fn add_folder(self: &Rc<Self>) {
        self.collection_dialog(false);
    }

    pub(super) fn manage(self: &Rc<Self>) {
        self.collection_dialog(true);
    }

    fn collection_dialog(self: &Rc<Self>, manage: bool) {
        let target = self
            .source
            .index_target(&self.history.borrow().current.location);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(|| {
                let setup = query(&["setup"])?;
                let (editable, path) = setup
                    .trim_end()
                    .split_once('\t')
                    .ok_or("Update biv-index to configure collections.")?;
                Ok::<_, String>((
                    path.to_owned(),
                    editable == "1",
                    query(&["roots", "--status"])?,
                ))
            })
            .await;
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok(Ok((path, _, rows))) if manage && !rows.is_empty() => {
                    b.root_dialog(&path, &rows)
                }
                Ok(Ok((path, editable, rows))) => b.setup(target, &path, editable, rows.is_empty()),
                Ok(Err(e)) => b.message(&e),
                Err(_) => b.message(MISSING),
            }
        });
    }

    fn setup(self: &Rc<Self>, target: Option<Target>, index: &str, editable: bool, first: bool) {
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let title = if first {
            "Set up photo indexing"
        } else {
            "Add folder to collection"
        };
        let (d, body) = dialog(&v.borrow().window, title);
        body.append(&heading("Photo folder"));
        let folder = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let source = match &target {
            Some(Target::Folder(dir)) => dir.clone(),
            Some(Target::Vault(_, path, name)) => format!("Vault · {name}/{path}"),
            None => String::new(),
        };
        let path = note(&source);
        path.set_hexpand(true);
        folder.append(&gtk::Image::from_icon_name("folder-pictures-symbolic"));
        let placeholder = note("No folder selected");
        placeholder.set_hexpand(true);
        placeholder.set_visible(source.is_empty());
        path.set_visible(!source.is_empty());
        folder.append(&placeholder);
        folder.append(&path);
        let choose = gtk::Button::with_label("Choose folder…");
        choose.set_valign(gtk::Align::Center);
        if !matches!(target, Some(Target::Vault(..))) {
            folder.append(&choose);
        }
        body.append(&folder);
        let recursive = gtk::CheckButton::with_label("Include subfolders");
        recursive.set_active(true);
        body.append(&recursive);
        body.append(&heading("Collection name"));
        let name = gtk::Entry::builder()
            .text("Photos")
            .activates_default(true)
            .build();
        body.append(&name);
        if !first {
            body.append(&note("Use an existing name to combine folders."));
        }
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        body.append(&heading("Local index"));
        let storage = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        storage.append(&gtk::Image::from_icon_name("drive-harddisk-symbolic"));
        let location = note(index);
        location.set_hexpand(true);
        storage.append(&location);
        let store_in = Rc::new(RefCell::new(None));
        if editable {
            let change = gtk::Button::with_label("Change…");
            change.set_valign(gtk::Align::Center);
            let dialog = d.downgrade();
            let selected = store_in.clone();
            change.connect_clicked(move |_| {
                if let Some(d) = dialog.upgrade() {
                    let label = location.clone();
                    let selected = selected.clone();
                    folder_picker(&d, "Choose where to store the index", move |dir| {
                        label.set_text(
                            &Path::new(&dir)
                                .join("biv/collections.sqlite")
                                .display()
                                .to_string(),
                        );
                        selected.replace(Some(dir));
                    });
                }
            });
            storage.append(&change);
        }
        body.append(&storage);
        body.append(&note("BIV saves names, dates, camera details, GPS and previews here unencrypted. Use Rescan in Manage collections to pick up changes."));
        body.append(&note(match &target {
            Some(Target::Vault(..)) => {
                "Only locally available originals are scanned. Rescan later to fill gaps."
            }
            _ => "Scanning reads photos on network shares too. Originals stay in place.",
        }));
        let accept = actions(&d, &body, "Cancel", Some("Add and scan")).unwrap();
        accept.add_css_class("suggested-action");
        d.set_default_widget(Some(&accept));
        let weak = Rc::downgrade(self);
        let dialog = d.downgrade();
        let folder_label = path.clone();
        choose.connect_clicked(move |_| {
            if let Some(d) = dialog.upgrade() {
                let label = folder_label.clone();
                let placeholder = placeholder.clone();
                folder_picker(&d, "Choose photo folder", move |dir| {
                    placeholder.set_visible(false);
                    label.set_text(&dir);
                    label.set_visible(true);
                });
            }
        });
        let accept_button = accept.downgrade();
        let folder_name = path.downgrade();
        let collection_name = name.downgrade();
        let validate = move || {
            if let (Some(button), Some(path), Some(name)) = (
                accept_button.upgrade(),
                folder_name.upgrade(),
                collection_name.upgrade(),
            ) {
                let text = name.text();
                let collection = text.trim();
                button.set_sensitive(!path.text().is_empty() && !collection.is_empty());
            }
        };
        validate();
        let validate_folder = validate.clone();
        path.connect_label_notify(move |_| validate_folder());
        name.connect_changed(move |_| validate());
        let dialog = d.downgrade();
        accept.connect_clicked(move |_| {
            if let (Some(d), Some(b)) = (dialog.upgrade(), weak.upgrade()) {
                let collection = name.text().trim().to_owned();
                let mut args = match &target {
                    Some(Target::Vault(bucket, dir, title)) => vec![
                        "add-vault".into(),
                        collection.clone(),
                        bucket.clone(),
                        dir.clone(),
                        title.clone(),
                    ],
                    _ => vec!["add".into(), collection.clone(), path.text().to_string()],
                };
                if !recursive.is_active() {
                    args.push("--folder-only".into());
                }
                if let Some(dir) = store_in.borrow().as_ref() {
                    args.extend(["--store-in".into(), dir.clone()]);
                }
                b.update_collection(args, Some(collection));
                d.close();
            }
        });
        d.present();
    }

    fn root_dialog(self: &Rc<Self>, path: &str, rows: &str) {
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let (d, body) = dialog(&v.borrow().window, "Manage collections");
        d.set_default_width(560);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let mut previous = "";
        let mut busy = false;
        for line in rows.lines() {
            let parts = line.split('\t').collect::<Vec<_>>();
            let [id, name, label, report, state @ ..] = parts.as_slice() else {
                continue;
            };
            busy |= state == ["busy"];
            let resume = state == ["resume"];
            if previous != *name {
                let group = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                let title = heading(name);
                title.set_hexpand(true);
                group.append(&title);
                let open = gtk::Button::with_label("Open collection");
                let weak = Rc::downgrade(self);
                let dialog = d.downgrade();
                let collection = name.to_string();
                open.connect_clicked(move |_| {
                    if let (Some(b), Some(d)) = (weak.upgrade(), dialog.upgrade()) {
                        b.show_gallery(&collection);
                        d.close();
                    }
                });
                group.append(&open);
                list.append(&group);
                previous = name;
            }
            let row = gtk::Box::new(gtk::Orientation::Vertical, 8);
            row.set_margin_top(12);
            row.set_margin_bottom(12);
            row.set_margin_start(12);
            row.set_margin_end(12);
            let folder = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            folder.append(&gtk::Image::from_icon_name("folder-symbolic"));
            folder.append(&heading(label));
            row.append(&folder);
            row.append(&note(report));
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            buttons.set_halign(gtk::Align::End);
            let scan_label = if resume { "Resume" } else { "Rescan" };
            for (text, scan) in [(scan_label, true), ("Forget…", false)] {
                let button = gtk::Button::with_label(text);
                button.set_sensitive(!busy);
                if scan && resume {
                    button.add_css_class("suggested-action");
                    button.set_tooltip_text(Some(
                        "Check for changes and continue indexing unfinished photos",
                    ));
                }
                let (id, name, label) = (id.to_string(), name.to_string(), label.to_string());
                let weak = Rc::downgrade(self);
                let dialog = d.downgrade();
                button.connect_clicked(move |_| {
                    let (Some(b), Some(d)) = (weak.upgrade(), dialog.upgrade()) else {
                        return;
                    };
                    if scan {
                        b.update_collection(vec!["scan".into(), id.clone()], Some(name.clone()))
                    } else {
                        b.confirm_forget(&id, &label)
                    }
                    d.close()
                });
                buttons.append(&button);
            }
            row.append(&buttons);
            list.append(&gtk::Frame::builder().child(&row).build());
        }
        if busy {
            body.append(&note("A collection update is running. Reopen this dialog after it finishes to make changes."));
        }
        body.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .min_content_height(160)
                .max_content_height(420)
                .propagate_natural_height(true)
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
        );
        let location = note(path);
        location.set_selectable(true);
        location.set_margin_top(8);
        body.append(
            &gtk::Expander::builder()
                .label("Local index location")
                .child(&location)
                .build(),
        );
        let add = actions(&d, &body, "Close", Some("Add folder…")).unwrap();
        add.set_sensitive(!busy);
        let weak = Rc::downgrade(self);
        let dialog = d.downgrade();
        add.connect_clicked(move |_| {
            if let (Some(b), Some(d)) = (weak.upgrade(), dialog.upgrade()) {
                b.add_folder();
                d.close();
            }
        });
        d.present();
    }

    fn confirm_forget(self: &Rc<Self>, id: &str, label: &str) {
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let (d, body) = dialog(&v.borrow().window, "Forget indexed folder?");
        body.append(&note(&format!(
            "Remove saved metadata and previews for {label}? Original files will stay in place."
        )));
        let accept = actions(&d, &body, "Cancel", Some("Forget")).unwrap();
        accept.add_css_class("destructive-action");
        let id = id.to_owned();
        let weak = Rc::downgrade(self);
        let dialog = d.downgrade();
        accept.connect_clicked(move |_| {
            if let (Some(b), Some(d)) = (weak.upgrade(), dialog.upgrade()) {
                b.update_collection(vec!["forget".into(), id.clone()], None);
                d.close();
            }
        });
        d.present();
    }

    fn update_collection(self: &Rc<Self>, args: Vec<String>, open: Option<String>) {
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let Ok(exe) = helper() else {
            self.message(MISSING);
            return;
        };
        let argv = std::iter::once(exe.as_os_str())
            .chain([OsStr::new("--progress")])
            .chain(args.iter().map(OsStr::new))
            .collect::<Vec<_>>();
        let Ok(child) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE) else {
            self.message(MISSING);
            return;
        };
        if !self.loading.get() {
            self.message("");
        }
        let (progress, body) = dialog(&v.borrow().window, "Updating collection");
        progress.set_modal(false);
        let status = heading(if open.is_some() {
            "Finding photos…"
        } else {
            "Removing saved entries…"
        });
        let bar = gtk::ProgressBar::new();
        bar.set_visible(false);
        body.append(&status);
        body.append(&bar);
        if open.is_some() {
            body.append(&note(
                "You can keep browsing. Stop saves your progress. Choose Resume in Manage collections to continue later.",
            ));
        }
        actions(&progress, &body, "Stop", None);
        let stopped = Rc::new(Cell::new(false));
        let requested = stopped.clone();
        let process = child.clone();
        progress.connect_close_request(move |_| {
            if process.identifier().is_some() {
                requested.set(true);
                process.force_exit()
            }
            glib::Propagation::Proceed
        });
        let before = self.history.borrow().current.location.clone();
        let weak = Rc::downgrade(self);
        progress.present();
        glib::spawn_future_local(async move {
            let stream = gio::DataInputStream::new(&child.stdout_pipe().unwrap());
            let mut failure = None;
            while let Ok(Some(line)) = stream.read_line_future(glib::Priority::DEFAULT).await {
                let line = String::from_utf8_lossy(&line);
                if line == "folder-added" {
                    if let Some(b) = weak.upgrade() {
                        b.discover_collections();
                    }
                } else if let Some(message) = line.strip_prefix("error\t") {
                    failure = Some(message.chars().take(300).collect::<String>());
                } else if let Some(counts) = line.strip_prefix("progress\t")
                    && let Some((done, total)) = counts.split_once('\t')
                    && let (Ok(done), Ok(total)) = (done.parse::<usize>(), total.parse::<usize>())
                {
                    if done >= total {
                        status.set_text("Finishing the index…");
                        bar.set_fraction(1.);
                    } else {
                        status.set_text(&format!("Indexing photos · {done} of {total}"));
                        bar.set_fraction(done as f64 / total as f64);
                    }
                    bar.set_visible(true);
                }
            }
            let result = child.wait_future().await;
            progress.destroy();
            let Some(b) = weak.upgrade() else { return };
            b.discover_collections();
            match result {
                Ok(()) if child.is_successful() => {
                    let unchanged = b.history.borrow().current.location == before;
                    if let Some(name) = open
                        && unchanged
                        && b.grid.is_mapped()
                    {
                        b.show_gallery(&name);
                    } else if b.source.is_gallery(&b.snapshot().location) {
                        let visit = b.snapshot();
                        b.navigate(Travel::Refresh, visit);
                    } else {
                        b.message("Collection updated. Open All Photos to browse.")
                    }
                }
                Ok(()) if stopped.get() => {
                    let notice = if open.is_some() {
                        "Scan stopped. Choose Resume in Manage collections to continue."
                    } else {
                        "Update stopped."
                    };
                    if !b.loading.get() && b.source.is_gallery(&b.history.borrow().current.location)
                    {
                        b.navigate_with_notice(Travel::Refresh, b.snapshot(), Some(notice));
                    } else {
                        b.message(notice);
                    }
                }
                Ok(()) => b.message(
                    failure
                        .as_deref()
                        .unwrap_or("Collection update failed. Check Manage collections."),
                ),
                Err(e) => b.message(&e.to_string()),
            }
        });
    }
}
