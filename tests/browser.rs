//! Run with a display using cargo test --test browser -- --ignored.
use better_image_view::{open_collection, open_path};
use gtk::{gdk, glib, prelude::*};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let context = glib::MainContext::default();
    while !done() {
        assert!(Instant::now() < deadline, "GTK operation timed out");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn key(stack: &gtk::Stack, key: gdk::Key, modifiers: gdk::ModifierType) {
    let controller = stack
        .visible_child()
        .unwrap()
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
        .unwrap();
    assert!(controller.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers]));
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
        .and_downcast::<gtk::Paned>()
        .unwrap()
}

fn grid_view(stack: &gtk::Stack) -> gtk::GridView {
    split(stack)
        .start_child()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap()
        .child()
        .and_downcast::<gtk::GridView>()
        .unwrap()
}

fn preview(stack: &gtk::Stack) -> gtk::Picture {
    split(stack)
        .end_child()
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
    use gdk::Key;
    let plain = gdk::ModifierType::empty();
    let alt = gdk::ModifierType::ALT_MASK;
    gtk::init().unwrap();
    let window = gtk::ApplicationWindow::builder()
        .default_width(800)
        .default_height(500)
        .build();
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
    grid.emit_by_name::<()>("activate", &[&0u32]);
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
    assert!(window.title().unwrap().starts_with("b.jpg"));
    key(&stack, Key::Right, plain);
    assert!(window.title().unwrap().starts_with("c.jpg"));
    key(&stack, Key::Return, plain);
    assert_eq!(stack.visible_child_name().as_deref(), Some("browser"));
    assert_eq!(rows.selected(), 1);
    assert!(grid.max_columns() > 1);
    key(&stack, Key::Escape, plain);
    key(&stack, Key::Escape, plain);
    assert_eq!(window.child().unwrap(), original);

    // An image launch offers Preview on Enter and returns to the same selection.
    open_path(&window, &subdir.join("a.jpg")).unwrap();
    let stack = window.child().and_downcast::<gtk::Stack>().unwrap();
    key(&stack, Key::Return, plain);
    let picture = preview(&stack);
    wait_until(|| picture.paintable().is_some());
    assert!(picture.is_mapped());
    key(&stack, Key::p, plain);
    assert!(!picture.is_mapped());
    assert!(picture.paintable().is_none());
    key(&stack, Key::Escape, plain);
    key(&stack, Key::Escape, plain);
    assert_eq!(window.child().unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();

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
    key(&stack, Key::Escape, plain);
    assert_eq!(window.child().unwrap(), original);
    window.close();
}
