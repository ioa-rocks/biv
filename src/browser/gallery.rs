//! Explicit collection actions. Reading a folder or constructing the sidebar
//! never starts biv-index, opens SQLite or opts a source in.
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

fn query(command: &str) -> Result<String, String> {
    let out = Command::new(helper()?)
        .arg(command)
        .output()
        .map_err(|_| MISSING.to_owned())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    String::from_utf8(out.stdout).map_err(|_| "Invalid index response".into())
}

fn note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(58)
        .selectable(true)
        .build()
}

fn dialog(window: &gtk::ApplicationWindow, title: &str) -> (gtk::Window, gtk::Box) {
    let dialog = gtk::Window::builder()
        .title(title)
        .transient_for(window)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(500)
        .build();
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
        if self.loading.get() {
            return;
        }
        let Some(target) = self
            .source
            .index_target(&self.history.borrow().current.location)
        else {
            self.message("Open the folder or Vault bucket you want to add first.");
            return;
        };
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let (d, body) = dialog(&v.borrow().window, "Add folder to collection");
        let label = match &target {
            Target::Folder(dir) => dir.clone(),
            Target::Vault(_, folder, name) => format!("Vault · {name}/{folder}"),
        };
        let path = note(&label);
        path.add_css_class("heading");
        body.append(&path);
        body.append(&note("Include subfolders. Save names, dates, camera details, GPS and small previews unencrypted on this device. Originals stay in place."));
        body.append(&note(match &target {
            Target::Folder(_)=>"Hidden entries and symbolic links are skipped. Scanning a network folder reads photos over the network.",
            Target::Vault(..)=>"Only locally available originals are scanned. Other photos are listed by name and tag until a later rescan.",
        }));
        body.append(&note(
            "Collection name · type an existing name to add another folder",
        ));
        let name = gtk::Entry::builder()
            .text("Photos")
            .activates_default(true)
            .build();
        body.append(&name);
        let accept = actions(&d, &body, "Cancel", Some("Add and scan")).unwrap();
        accept.add_css_class("suggested-action");
        d.set_default_widget(Some(&accept));
        name.grab_focus();
        name.select_region(0, -1);
        let weak = Rc::downgrade(self);
        let dialog = d.downgrade();
        accept.connect_clicked(move |_| {
            if let (Some(d), Some(b)) = (dialog.upgrade(), weak.upgrade()) {
                let collection = name.text().trim().to_owned();
                if collection.is_empty() {
                    return;
                }
                let args = match &target {
                    Target::Folder(path) => vec!["add".into(), collection.clone(), path.clone()],
                    Target::Vault(bucket, path, title) => vec![
                        "add-vault".into(),
                        collection.clone(),
                        bucket.clone(),
                        path.clone(),
                        title.clone(),
                    ],
                };
                b.update_collection(args, Some(collection));
                d.close();
            }
        });
        d.present();
    }

    pub(super) fn manage(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result =
                gio::spawn_blocking(|| Ok::<_, String>((query("path")?, query("roots")?))).await;
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok(Ok((path, rows))) => b.root_dialog(path.trim(), &rows),
                Ok(Err(e)) => b.message(&e),
                Err(_) => b.message(MISSING),
            }
        });
    }

    fn root_dialog(self: &Rc<Self>, path: &str, rows: &str) {
        let Some(v) = self.viewer.upgrade() else {
            return;
        };
        let (d, body) = dialog(&v.borrow().window, "Manage collections");
        body.append(&note(&format!("Local index\n{path}")));
        body.append(&note("Forget removes the saved metadata and previews for that folder. Original files are never deleted."));
        if rows.is_empty() {
            body.append(&note(
                "No indexed folders. Open a folder and choose Add this folder… in Collections.",
            ));
        } else {
            let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
            for line in rows.lines() {
                let parts = line.split('\t').collect::<Vec<_>>();
                let [id, name, label, report] = parts.as_slice() else {
                    continue;
                };
                let title = note(name);
                title.add_css_class("heading");
                list.append(&title);
                list.append(&note(label));
                let detail = note(report);
                detail.add_css_class("dim-label");
                list.append(&detail);
                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                for (text, op) in [
                    ("Open collection", "open"),
                    ("Rescan", "scan"),
                    ("Forget…", "forget"),
                ] {
                    let button = gtk::Button::with_label(text);
                    let (id, name, label) = (id.to_string(), name.to_string(), label.to_string());
                    let weak = Rc::downgrade(self);
                    let dialog = d.downgrade();
                    button.connect_clicked(move |_| {
                        let (Some(b), Some(d)) = (weak.upgrade(), dialog.upgrade()) else {
                            return;
                        };
                        match op {
                            "open" => b.show_gallery(&name),
                            "scan" => {
                                b.update_collection(vec![op.into(), id.clone()], Some(name.clone()))
                            }
                            _ => b.confirm_forget(&id, &label),
                        }
                        d.close()
                    });
                    actions.append(&button);
                }
                list.append(&actions);
                list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            body.append(
                &gtk::ScrolledWindow::builder()
                    .child(&list)
                    .min_content_height(240)
                    .vexpand(true)
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .build(),
            );
        }
        actions(&d, &body, "Close", None);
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
            .chain(args.iter().map(OsStr::new))
            .collect::<Vec<_>>();
        let Ok(child) = gio::Subprocess::newv(
            &argv,
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
        ) else {
            self.message(MISSING);
            return;
        };
        let (progress, body) = dialog(&v.borrow().window, "Updating collection");
        progress.set_modal(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        body.append(&spinner);
        body.append(&note("Updating the local index. You can keep browsing. A stopped scan can be resumed with Rescan."));
        actions(&progress, &body, "Stop", None);
        let process = child.clone();
        progress.connect_close_request(move |_| {
            if process.identifier().is_some() {
                process.force_exit()
            }
            glib::Propagation::Proceed
        });
        let before = self.history.borrow().current.location.clone();
        let weak = Rc::downgrade(self);
        progress.present();
        glib::spawn_future_local(async move {
            let result = child.communicate_utf8_future(None).await;
            progress.destroy();
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok((_, _)) if child.is_successful() => {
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
                Ok((_, err)) => b.message(
                    err.as_deref()
                        .map(|e| e.trim())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Update stopped. Choose Rescan in Manage collections."),
                ),
                Err(e) => b.message(&e.to_string()),
            }
        });
    }
}
