//! Run with a display using cargo test --test browser -- --ignored.
use better_image_view::{open_collection, open_path};
use gtk::{gdk, glib, prelude::*};
use std::sync::mpsc;
use std::time::{Duration, Instant};

// The windows exercise keyboard focus on the same display.
static DISPLAY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[track_caller]
fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let context = glib::MainContext::default();
    while !done() {
        assert!(Instant::now() < deadline, "GTK operation timed out");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn navigation(window: &gtk::ApplicationWindow) -> Option<gtk::EventControllerKey> {
    window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .find(|c| c.name().as_deref() == Some("biv-navigation"))
}

fn key(stack: &gtk::Stack, key: gdk::Key, modifiers: gdk::ModifierType) {
    let window = stack
        .root()
        .and_downcast::<gtk::ApplicationWindow>()
        .unwrap();
    let args: &[&dyn glib::value::ToValue] = &[&key, &0u32, &modifiers];
    if let Some(nav) = navigation(&window)
        && nav.emit_by_name::<bool>("key-pressed", args)
    {
        return;
    }
    let child = stack.visible_child().unwrap();
    assert!(
        child.has_focus() || child.focus_child().is_some(),
        "{key:?} cannot reach the focused page"
    );
    let controller = child
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .unwrap();
    assert!(controller.emit_by_name::<bool>("key-pressed", args));
}

fn workspace(stack: &gtk::Stack) -> gtk::Widget {
    stack
        .child_by_name("browser")
        .unwrap()
        .last_child()
        .unwrap()
}

fn split(stack: &gtk::Stack) -> gtk::Paned {
    workspace(stack)
        .last_child()
        .unwrap()
        .last_child()
        .unwrap()
        .prev_sibling()
        .and_downcast::<gtk::Paned>()
        .unwrap()
}

fn grid_view(stack: &gtk::Stack) -> gtk::GridView {
    split(stack)
        .end_child()
        .and_downcast::<gtk::Overlay>()
        .unwrap()
        .child()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap()
        .child()
        .and_downcast::<gtk::GridView>()
        .unwrap()
}

fn preview(stack: &gtk::Stack) -> gtk::Picture {
    split(stack)
        .start_child()
        .unwrap()
        .first_child()
        .and_downcast::<gtk::Overlay>()
        .unwrap()
        .child()
        .and_downcast::<gtk::Picture>()
        .unwrap()
}

fn has_thumbnail(widget: &gtk::Widget) -> bool {
    if let Some(image) = widget.downcast_ref::<gtk::Image>() {
        return image
            .paintable()
            .and_downcast::<gdk::MemoryTexture>()
            .is_some_and(|t| t.width() == 180 && t.height() == 180);
    }
    let mut child = widget.first_child();
    while let Some(w) = child {
        if has_thumbnail(&w) {
            return true;
        }
        child = w.next_sibling();
    }
    false
}

#[test]
#[ignore = "requires a GTK display"]
fn folder_and_collection_round_trips() {
    let _display = DISPLAY_LOCK.lock().unwrap();
    use gdk::Key;
    let plain = gdk::ModifierType::empty();
    let alt = gdk::ModifierType::ALT_MASK;
    gtk::init().unwrap();
    let window = gtk::ApplicationWindow::builder()
        .default_width(900)
        .default_height(500)
        .build();
    let header = gtk::HeaderBar::new();
    window.set_titlebar(Some(&header));
    let original = gtk::Label::new(Some("Gallery"));
    window.set_child(Some(&original));
    window.present();

    let dir = std::env::temp_dir().join(format!("biv-ui-{}", std::process::id()));
    let subdir = dir.join("sub");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(&subdir).unwrap();
    for file in ["a.jpg", "b.jpg", "c.jpg"] {
        std::fs::copy("test/flower.jpg", subdir.join(file)).unwrap();
    }
    open_path(&window, &dir).unwrap();
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    let grid = grid_view(&stack);
    let rows = grid.model().and_downcast::<gtk::SingleSelection>().unwrap();
    wait_until(|| rows.n_items() == 1);
    assert!(header.title_widget().is_some());
    grid.emit_by_name::<()>("activate", &[&0u32]);
    wait_until(|| rows.n_items() == 3);
    let trail = header.title_widget().unwrap().first_child().unwrap();
    let parent = trail
        .last_child()
        .unwrap()
        .prev_sibling()
        .and_downcast::<gtk::Button>()
        .unwrap();
    parent.emit_clicked();
    wait_until(|| rows.n_items() == 1);
    key(&stack, Key::Left, alt);
    wait_until(|| rows.n_items() == 3);
    let page = stack.visible_child().unwrap();
    let search = page
        .first_child()
        .unwrap()
        .next_sibling()
        .and_downcast::<gtk::SearchBar>()
        .unwrap();
    assert!(!search.is_search_mode());
    key(&stack, Key::f, gdk::ModifierType::CONTROL_MASK);
    assert!(search.is_search_mode());
    let entry = search.child().and_downcast::<gtk::SearchEntry>().unwrap();
    entry.set_text("c.jpg");
    wait_until(|| rows.n_items() == 1);
    key(&stack, Key::Escape, plain);
    assert!(!search.is_search_mode());
    wait_until(|| rows.n_items() == 3);
    rows.set_selected(1);
    key(&stack, Key::Left, alt);
    wait_until(|| rows.n_items() == 1);
    key(&stack, Key::Right, alt);
    wait_until(|| rows.n_items() == 3);
    assert_eq!(rows.selected(), 1);
    let places = workspace(&stack).first_child().unwrap();
    assert!(places.is_mapped());
    key(&stack, Key::F6, plain);
    assert!(places.focus_child().is_some());
    key(&stack, Key::Escape, plain);
    assert!(places.focus_child().is_none());
    key(&stack, Key::F9, plain);
    assert!(!places.is_mapped());
    key(&stack, Key::F9, plain);
    assert!(places.is_mapped());
    assert_eq!(rows.selected(), 1);
    assert!(!has_thumbnail(grid.upcast_ref()));
    let picture = preview(&stack);
    assert!(!picture.is_mapped());
    key(&stack, Key::p, plain);
    wait_until(|| picture.paintable().is_some());
    assert!(picture.is_mapped());
    rows.set_selected(2);
    assert!(picture.paintable().is_none());
    rows.set_selected(1);
    key(&stack, Key::t, plain);
    assert!(!picture.is_mapped());
    wait_until(|| has_thumbnail(grid.upcast_ref()));
    grid.emit_by_name::<()>("activate", &[&1u32]);
    assert!(header.title_widget().is_none());
    assert!(window.title().unwrap().starts_with("b.jpg"));
    key(&stack, Key::Right, plain);
    assert!(window.title().unwrap().starts_with("c.jpg"));
    key(&stack, Key::Return, plain);
    assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
    assert_eq!(rows.selected(), 1);
    assert!(grid.max_columns() > 1);
    key(&stack, Key::Escape, plain);
    assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
    assert_eq!(rows.selected(), 1);
    find_button(header.upcast_ref(), "Return to image")
        .unwrap()
        .emit_clicked();
    assert_eq!(stack.visible_child_name().as_deref(), Some("viewer"));
    key(&stack, Key::Escape, plain);
    assert!(header.title_widget().is_none());
    assert_eq!(window.child().unwrap(), original);
    assert!(navigation(&window).is_none());

    // Start with only one image, then switch to a different folder in Preview.
    // Its middle image has the same basename as the original.
    std::fs::copy("test/flower.jpg", dir.join("b.jpg")).unwrap();
    open_path(&window, &dir.join("b.jpg")).unwrap();
    assert!(window.title().unwrap().ends_with("1 / 1"));
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    key(&stack, Key::Return, plain);
    let picture = preview(&stack);
    wait_until(|| picture.paintable().is_some());
    assert!(picture.is_mapped());
    let grid = grid_view(&stack);
    let rows = grid.model().and_downcast::<gtk::SingleSelection>().unwrap();
    grid.emit_by_name::<()>("activate", &[&0u32]);
    wait_until(|| rows.n_items() == 3);
    grid.emit_by_name::<()>("activate", &[&1u32]);
    let viewer = stack.child_by_name("viewer").unwrap();
    assert_eq!(stack.visible_child().unwrap(), viewer);
    assert!(viewer.has_focus() || viewer.focus_child().is_some());
    assert!(window.title().unwrap().ends_with("2 / 3"));
    // Each key should work as the first key after a focus-losing switch.
    for (paging_key, name) in [
        (Key::Page_Down, "c.jpg"),
        (Key::Left, "b.jpg"),
        (Key::Page_Up, "a.jpg"),
        (Key::Right, "b.jpg"),
    ] {
        gtk::prelude::GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
        key(&stack, paging_key, plain);
        assert!(window.title().unwrap().starts_with(name));
        assert!(viewer.has_focus() || viewer.focus_child().is_some());
    }
    key(&stack, Key::Return, plain);
    assert_eq!(rows.selected(), 1);
    key(&stack, Key::p, plain);
    assert!(!picture.is_mapped());
    assert!(picture.paintable().is_none());
    key(&stack, Key::Escape, plain);
    assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
    key(&stack, Key::q, plain);
    assert!(header.title_widget().is_none());
    assert_eq!(window.child().unwrap(), original);
    assert!(navigation(&window).is_none());
    std::fs::remove_dir_all(dir).unwrap();

    // A host with its own title widget keeps it throughout the session.
    let custom = gtk::Label::new(Some("My other app"));
    header.set_title_widget(Some(&custom));
    let (tx, rx) = mpsc::channel();
    open_collection(
        &window,
        vec!["same.jpg".into(), "same.jpg".into()],
        1,
        move |index| {
            tx.send(index).unwrap();
            Ok(include_bytes!("../test/flower.jpg").to_vec())
        },
    )
    .unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), 1);
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    key(&stack, Key::Return, plain);
    let rows = grid_view(&stack)
        .model()
        .and_downcast::<gtk::SingleSelection>()
        .unwrap();
    wait_until(|| rows.n_items() == 2);
    assert_eq!(rows.selected(), 1);
    assert!(!preview(&stack).is_mapped());
    assert!(!workspace(&stack).first_child().unwrap().is_mapped());
    assert!(rx.try_recv().is_err());
    key(&stack, Key::Escape, plain);
    assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
    key(&stack, Key::q, plain);
    assert_eq!(header.title_widget().unwrap(), custom);
    assert_eq!(window.child().unwrap(), original);
    assert!(navigation(&window).is_none());

    // A tree uses provider indices, including after filtering by metadata.
    use better_image_view::{BrowserImage::Item, BrowserPanel, ImageTree, TreeItem, browse_tree};
    use std::{path::Path, rc::Rc, sync::Arc};
    struct Photos(mpsc::Sender<usize>);
    impl ImageTree for Photos {
        fn title(&self) -> &str {
            "Photos"
        }
        fn list(&self, _: &Path) -> Result<Vec<TreeItem>, String> {
            Ok(vec![
                TreeItem::Folder("next".into()),
                TreeItem::Image {
                    index: 19,
                    name: "zoo.jpg".into(),
                    keywords: vec![],
                },
                TreeItem::Image {
                    index: 42,
                    name: "flower.jpg".into(),
                    keywords: vec!["Blossom".into()],
                },
            ])
        }
        fn read(&self, index: usize) -> Result<Vec<u8>, String> {
            self.0.send(index).unwrap();
            Ok(include_bytes!("../test/flower.jpg").to_vec())
        }
    }
    let (tx, rx) = mpsc::channel();
    let handle = Rc::new(std::cell::RefCell::new(None));
    let out = handle.clone();
    let panel = BrowserPanel {
        widget: gtk::Box::new(gtk::Orientation::Vertical, 0),
        on_folder: Rc::new(move |path, _, view| {
            assert_eq!(path, Path::new("Tokyo"));
            out.replace(Some(view));
        }),
    };
    browse_tree(&window, Arc::new(Photos(tx)), Path::new("Tokyo"), panel);
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    let grid = grid_view(&stack);
    let rows = grid.model().unwrap();
    wait_until(|| rows.n_items() == 3);
    let view = handle.take().unwrap();
    assert_eq!(view.images(), [Item(42), Item(19)]);
    view.show_only([Item(19)]);
    assert_eq!(rows.n_items(), 1);
    view.clear_filter();
    assert_eq!(rows.n_items(), 3);
    key(&stack, Key::f, gdk::ModifierType::CONTROL_MASK);
    let search = stack
        .visible_child()
        .unwrap()
        .first_child()
        .unwrap()
        .next_sibling()
        .and_downcast::<gtk::SearchBar>()
        .unwrap();
    let entry = search.child().and_downcast::<gtk::SearchEntry>().unwrap();
    entry.set_text("blossom");
    wait_until(|| rows.n_items() == 1);
    assert!(rx.try_recv().is_err());
    assert_eq!(view.images(), [Item(42)]);
    view.show_only(view.images());
    entry.set_text("");
    assert_eq!(rows.n_items(), 1);
    grid.emit_by_name::<()>("activate", &[&0u32]);
    assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), 42);
    assert!(window.title().unwrap().starts_with("flower.jpg"));
    assert!(window.title().unwrap().ends_with("1 / 1"));
    window.close();
}

fn find_button(root: &gtk::Widget, tip: &str) -> Option<gtk::Button> {
    if root.tooltip_text().as_deref() == Some(tip) {
        return root.clone().downcast().ok();
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if let Some(button) = find_button(&w, tip) {
            return Some(button);
        }
        child = w.next_sibling();
    }
    None
}

// Build an EXIF GPS directory at 35° N, 140° E for an offline gallery test.
fn located_photo() -> Vec<u8> {
    let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
    let field = |tag: u16, kind: u16, count: u32, value: u32| {
        [
            tag.to_le_bytes().as_slice(),
            &kind.to_le_bytes(),
            &count.to_le_bytes(),
            &value.to_le_bytes(),
        ]
        .concat()
    };
    exif.extend(field(0x8825, 4, 1, 26));
    exif.extend([0, 0, 0, 0, 4, 0]);
    exif.extend(field(1, 2, 2, b'N' as u32));
    exif.extend(field(2, 5, 3, 80));
    exif.extend(field(3, 2, 2, b'E' as u32));
    exif.extend(field(4, 5, 3, 104));
    exif.extend([0; 4]);
    for n in [35u32, 1, 0, 1, 0, 1, 140, 1, 0, 1, 0, 1] {
        exif.extend(n.to_le_bytes());
    }
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
    jpeg.extend(((exif.len() + 2) as u16).to_be_bytes());
    jpeg.extend(exif);
    jpeg.extend(&include_bytes!("../test/flower.jpg")[2..]);
    jpeg
}

#[test]
#[ignore = "requires a GTK display"]
fn vault_round_trip() {
    let _display = DISPLAY_LOCK.lock().unwrap();
    use gdk::Key;
    use std::{
        env, fs,
        os::unix::{fs::PermissionsExt, net::UnixListener},
        process::Command,
    };

    // Isolate GTK and the environment from the other test and any real Vault.
    let Some(root) = env::var_os("BIV_TEST_ROOT") else {
        let dir = env::temp_dir().join(format!("biv-vault-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let helper = dir.join("helper");
        fs::write(&helper, include_str!("vault-helper.sh")).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir_all(dir.join("store/vault")).unwrap();
        let _socket = UnixListener::bind(dir.join("store/vault/control.sock")).unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "vault_round_trip", "--nocapture"])
            .env("BIV_TEST_ROOT", &dir)
            .env("BIV_FABRIC_STATE", &dir)
            .env("BIV_VAULT_HELPER", &helper)
            .env("BIV_INDEX_DIR", dir.join("index"))
            .env(
                "BIV_INDEX_HELPER",
                env::var_os("BIV_TEST_INDEX_HELPER").unwrap_or_default(),
            )
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(status.success());
        return;
    };
    let root = std::path::PathBuf::from(root);
    let dir = root.join("local");
    fs::create_dir(&dir).unwrap();
    // A single unbroken filename must not widen every tile in the gallery.
    let long_name = format!("{}.jpg", "b".repeat(180));
    for file in ["a.jpg", &long_name, "c.jpg"] {
        fs::copy("test/flower.jpg", dir.join(file)).unwrap();
    }
    gtk::init().unwrap();
    let window = gtk::ApplicationWindow::builder()
        .default_width(1200)
        .default_height(600)
        .build();
    open_path(&window, &dir).unwrap();
    window.present();
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    let grid = grid_view(&stack);
    let rows = grid.model().and_downcast::<gtk::SingleSelection>().unwrap();
    let places = workspace(&stack).first_child().unwrap();
    let plain = gdk::ModifierType::empty();
    let alt = gdk::ModifierType::ALT_MASK;
    let open = |pos: u32| grid.emit_by_name::<()>("activate", &[&pos]);
    let wait_rows = |count| wait_until(|| grid.is_sensitive() && rows.n_items() == count);
    let overlay = stack
        .child_by_name("viewer")
        .unwrap()
        .first_child()
        .unwrap();
    let status = overlay
        .first_child()
        .unwrap()
        .next_sibling()
        .and_downcast::<gtk::Label>()
        .unwrap();
    let info = status.next_sibling().and_downcast::<gtk::Label>().unwrap();
    let reads = || fs::read_to_string(root.join("reads")).unwrap_or_default();

    // Discovery cannot finish until the local folder is already usable.
    wait_rows(3);
    rows.set_selected(2);
    fs::write(root.join("ready"), []).unwrap();
    wait_until(|| find_button(&places, "Alpha").is_some());
    assert_eq!(rows.selected(), 2);
    key(&stack, Key::p, plain);
    wait_until(|| preview(&stack).paintable().is_some());
    for (i, bucket) in ["Alpha", "Beta"].iter().enumerate() {
        find_button(&places, bucket).unwrap().emit_clicked();
        wait_rows(1);
        assert!(!preview(&stack).is_mapped());
        open(0);
        wait_rows(2);
        key(&stack, Key::l, plain);
        let search = stack
            .visible_child()
            .unwrap()
            .first_child()
            .unwrap()
            .next_sibling()
            .and_downcast::<gtk::SearchBar>()
            .unwrap()
            .child()
            .and_downcast::<gtk::SearchEntry>()
            .unwrap();
        search.set_text("blossom");
        wait_rows(1);
        assert_eq!(reads().lines().count(), i);
        open(0);
        wait_until(|| info.text().starts_with("same.jpg"));
        assert_eq!(reads().lines().count(), i + 1);
        assert!(window.title().unwrap().starts_with("same.jpg"));
        key(&stack, Key::Delete, plain);
        assert_eq!(status.text(), "Read-only collection");
        key(&stack, Key::e, plain);
        assert!(status.text().contains("read-only"));
        key(&stack, Key::Escape, plain);
        assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
        assert_eq!(search.text(), "blossom");
        assert_eq!(rows.selected(), 0);
        key(&stack, Key::Escape, plain);
        wait_rows(2);
        rows.set_selected(1);
    }
    let tokens = reads();
    let tokens: Vec<_> = tokens.lines().collect();
    assert_eq!(tokens.len(), 2);
    assert_ne!(tokens[0], tokens[1]);
    for count in [1, 2, 1, 3] {
        key(&stack, Key::Left, alt);
        wait_rows(count);
        if count == 2 {
            assert_eq!(rows.selected(), 1);
        }
    }
    assert_eq!(rows.selected(), 2);
    key(&stack, Key::Right, alt);
    wait_rows(1);
    key(&stack, Key::Right, alt);
    wait_rows(2);

    rows.set_selected(0);
    key(&stack, Key::p, plain);
    wait_until(|| preview(&stack).paintable().is_some());
    assert_eq!(reads().lines().count(), 3);
    key(&stack, Key::t, plain);
    wait_until(|| has_thumbnail(grid.upcast_ref()));
    key(&stack, Key::t, plain);

    // Losing the daemon inside a subfolder must not strand Back in Vault.
    fs::write(root.join("offline"), []).unwrap();
    key(&stack, Key::Left, alt);
    wait_rows(3);
    assert!(preview(&stack).is_mapped());
    // A stale shortcut should leave the local selection alone too.
    find_button(&places, "Alpha").unwrap().emit_clicked();
    wait_rows(3);
    assert_eq!(rows.selected(), 2);
    key(&stack, Key::F5, plain);
    wait_rows(3);
    wait_until(|| find_button(&places, "Alpha").is_none());
    wait_until(|| preview(&stack).paintable().is_some());
    assert!(!root.join("index").exists());
    if env::var_os("BIV_TEST_INDEX_HELPER").is_some() {
        let dialog_named = |title: &str| {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.is_visible() && w.title().as_deref() == Some(title))
        };
        let setup = || {
            wait_until(|| dialog_named("Set up photo indexing").is_some());
            dialog_named("Set up photo indexing").unwrap()
        };
        find_button(&places, "All Photos").unwrap().emit_clicked();
        wait_rows(0);
        for action in ["Add folder…", "Manage collections…"] {
            find_button(&places, action).unwrap().emit_clicked();
            let dialog = setup();
            assert!(!dialog.default_widget().unwrap().is_sensitive());
            dialog.close();
            window.present();
            wait_until(|| window.is_active());
        }
        assert!(!root.join("index").exists());
        key(&stack, Key::Left, alt);
        wait_rows(3);
        // A collection is independent of the unavailable Vault.
        fs::create_dir(dir.join("Trip")).unwrap();
        fs::write(dir.join("Trip/rose.jpg"), located_photo()).unwrap();
        find_button(&places, "Add folder…").unwrap().emit_clicked();
        let dialog = setup();
        assert!(dialog.default_widget().unwrap().is_sensitive());
        dialog
            .default_widget()
            .and_downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait_rows(4);
        wait_until(|| has_thumbnail(grid.upcast_ref()));
        let multiple_columns = || {
            // GTK can recycle children in a different order from the model.
            // Look for an allocated tile beyond the first column.
            let mut child = grid.first_child();
            while let Some(tile) = child {
                if tile.is_mapped()
                    && tile.width() >= 180
                    && tile
                        .compute_bounds(&grid)
                        .is_some_and(|bounds| bounds.x() >= 180.)
                {
                    return true;
                }
                child = tile.next_sibling();
            }
            false
        };
        wait_until(multiple_columns);
        wait_until(|| {
            find_button(&places, "Photos").is_some_and(|button| button.has_css_class("current"))
        });
        find_button(&places, "Manage collections…")
            .unwrap()
            .emit_clicked();
        wait_until(|| dialog_named("Manage collections").is_some());
        let manage = dialog_named("Manage collections").unwrap();
        assert!(!GtkWindowExt::focus(&manage).is_some_and(|w| w.is::<gtk::Label>()));
        manage.close();
        // With no window manager under Xvfb, restore focus after the dialogs.
        window.present();
        wait_until(|| window.is_active());
        key(&stack, Key::m, plain);
        let panel = split(&stack).start_child().unwrap();
        let summary = panel
            .first_child()
            .unwrap()
            .first_child()
            .and_downcast::<gtk::Label>()
            .unwrap();
        let canvas = panel
            .first_child()
            .unwrap()
            .next_sibling()
            .and_downcast::<gtk::DrawingArea>()
            .unwrap();
        wait_until(|| canvas.width() > 0 && summary.text() == "1 on map · 3 without GPS");
        wait_until(multiple_columns);
        split(&stack).set_position(split(&stack).width() - 300);
        wait_until(|| grid.width() < 310 && !multiple_columns());
        split(&stack).set_position(350);
        wait_until(multiple_columns);
        let drag = canvas
            .observe_controllers()
            .iter::<glib::Object>()
            .flatten()
            .find_map(|c| c.downcast::<gtk::GestureDrag>().ok())
            .unwrap();
        let click_pin = || {
            drag.emit_by_name::<()>(
                "drag-begin",
                &[
                    &(canvas.width() as f64 / 2.),
                    &(canvas.height() as f64 / 2.),
                ],
            );
            drag.emit_by_name::<()>("drag-end", &[&0f64, &0f64]);
            rows.n_items() == 1
        };
        wait_until(click_pin);
        assert_eq!(summary.text(), "1 selected");
        let source_label = split(&stack)
            .next_sibling()
            .unwrap()
            .first_child()
            .and_downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(
            source_label.text(),
            dir.join("Trip/rose.jpg").to_str().unwrap()
        );
        key(&stack, Key::Escape, plain);
        wait_rows(4);
        key(&stack, Key::plus, plain);
        key(&stack, Key::_0, plain);
        key(&stack, Key::l, plain);
        let search = stack
            .visible_child()
            .unwrap()
            .first_child()
            .unwrap()
            .next_sibling()
            .and_downcast::<gtk::SearchBar>()
            .unwrap()
            .child()
            .and_downcast::<gtk::SearchEntry>()
            .unwrap();
        search.set_text("a.jpg");
        wait_until(|| summary.text() == "0 on map · 1 without GPS");
        assert_eq!(source_label.text(), dir.join("a.jpg").to_str().unwrap());
        search.set_text("Trip");
        wait_until(|| summary.text() == "1 on map");
        wait_rows(1);
        open(0);
        // GridView may clear focus after it emits activate on a double-click.
        GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
        let viewer = stack.child_by_name("viewer").unwrap();
        wait_until(|| viewer.has_focus() && info.text().starts_with("rose.jpg"));
        key(&stack, Key::p, plain);
        let panel = viewer.last_child().and_downcast::<gtk::Revealer>().unwrap();
        assert!(panel.reveals_child());
        key(&stack, Key::p, plain);
        key(&stack, Key::i, plain);
        assert!(info.is_visible());
        key(&stack, Key::i, plain);
        key(&stack, Key::Escape, plain);
        wait_rows(1);
        key(&stack, Key::Escape, plain);
        wait_rows(4);
        key(&stack, Key::p, plain);
        wait_until(|| preview(&stack).paintable().is_some());
        wait_until(|| grid.width() < 310);
        let selected = rows.selected();
        let click = split(&stack)
            .start_child()
            .unwrap()
            .observe_controllers()
            .iter::<glib::Object>()
            .flatten()
            .find_map(|c| c.downcast::<gtk::GestureClick>().ok())
            .unwrap();
        click.emit_by_name::<()>("pressed", &[&1i32, &10f64, &10f64]);
        assert!(grid.is_mapped());
        click.emit_by_name::<()>("pressed", &[&2i32, &10f64, &10f64]);
        assert!(viewer.is_mapped());
        key(&stack, Key::Escape, plain);
        assert!(preview(&stack).is_mapped());
        assert_eq!(rows.selected(), selected);
        key(&stack, Key::Escape, plain);
        assert!(preview(&stack).is_mapped());
        assert_eq!(rows.selected(), selected);
        key(&stack, Key::Left, alt);
        wait_rows(4);
        wait_until(|| preview(&stack).is_mapped());
        assert_eq!(rows.selected(), 3);
        key(&stack, Key::g, plain);
        wait_until(|| has_thumbnail(grid.upcast_ref()));

        let index = |args: &[&str]| {
            Command::new(env::var_os("BIV_INDEX_HELPER").unwrap())
                .args(args)
                .output()
                .unwrap()
        };
        let report = || {
            let output = index(&["roots"]);
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap()
        };
        fs::remove_file(root.join("offline")).unwrap();
        let bucket = format!("{:064}", 1);
        assert!(
            index(&["add-vault", "Photos", &bucket, "Trip", "Alpha"])
                .status
                .success()
        );
        assert!(report().contains("1 photo · 1 GPS unchecked · 0 cached previews"));
        key(&stack, Key::F5, plain);
        wait_rows(5);
        key(&stack, Key::m, plain);
        let summary = split(&stack)
            .start_child()
            .unwrap()
            .first_child()
            .unwrap()
            .first_child()
            .and_downcast::<gtk::Label>()
            .unwrap();
        wait_until(|| summary.text() == "1 on map · 3 without GPS · 1 GPS unchecked");
        wait_until(|| (split(&stack).position() - 350).abs() < 2);
        assert!(find_button(&places, "Photos").is_some());

        fs::write(root.join("held"), []).unwrap();
        assert!(index(&["scan", "2"]).status.success());
        assert!(report().contains("1 photo · 1 without GPS · 1 cached preview"));
        fs::write(root.join("offline"), []).unwrap();
        assert!(!index(&["scan", "2"]).status.success());
        let saved = report();
        assert!(saved.contains("Previous index retained"));
        assert!(saved.contains("Saved coverage · 1 photo · 1 without GPS"));
        let prior_reads = reads();
        key(&stack, Key::F5, plain);
        wait_until(|| summary.text() == "1 on map · 4 without GPS");
        key(&stack, Key::l, plain);
        search.set_text("remote.jpg");
        wait_rows(1);
        assert_eq!(source_label.text(), "Vault · Alpha/Trip/remote.jpg");
        wait_until(|| has_thumbnail(grid.upcast_ref()));
        assert_eq!(reads(), prior_reads);
        key(&stack, Key::Escape, plain);
        key(&stack, Key::m, plain);
        key(&stack, Key::Left, alt);
        wait_until(|| preview(&stack).is_mapped());
        wait_rows(4);
        open(3);
    } else {
        open(2);
    }
    wait_until(|| info.text().starts_with("c.jpg"));
    window.close();
}
