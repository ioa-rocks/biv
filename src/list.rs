//! Search on a virtualized list of labels. Opening the list never decodes files.
use super::*;

pub fn show(viewer: &Rc<RefCell<Viewer>>) {
    let v = viewer.borrow();
    let dialog = gtk::Window::builder()
        .title("Images")
        .modal(true)
        .transient_for(&v.window)
        .destroy_with_parent(true)
        .default_width(600)
        .default_height(560)
        .build();
    let names = gtk::StringList::new(&[]);
    for (i, path) in v.paths.iter().enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        names.append(&format!("{:>5}     {}", i + 1, name));
    }
    let filter = gtk::StringFilter::new(Some(gtk::StringObject::this_expression("string")));
    filter.set_ignore_case(true);
    let filtered = gtk::FilterListModel::new(Some(names), Some(filter.clone()));
    let selection = gtk::SingleSelection::new(Some(filtered));
    selection.set_selected(v.index as u32);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let label = gtk::Label::builder()
            .xalign(0.)
            .margin_top(7)
            .margin_bottom(7)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        item.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let row = item.downcast_ref::<gtk::ListItem>().unwrap();
        let text = row.item().and_downcast::<gtk::StringObject>().unwrap();
        row.child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .set_label(&text.string());
    });
    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Find an image")
        .hexpand(true)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.append(&search);
    body.append(&header);
    body.append(
        &gtk::ScrolledWindow::builder()
            .vexpand(true)
            .child(&list)
            .build(),
    );
    dialog.set_child(Some(&body));
    let choose = {
        let viewer = viewer.clone();
        let weak = dialog.downgrade();
        let selection = selection.clone();
        Rc::new(move |i: u32| {
            if let Some(item) = selection.item(i).and_downcast::<gtk::StringObject>()
                && let Some(n) = item
                    .string()
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
            {
                if let Some(dialog) = weak.upgrade() {
                    dialog.close()
                }
                viewer.borrow_mut().move_to(n - 1);
            }
        })
    };
    let pick = choose.clone();
    list.connect_activate(move |_, i| pick(i));
    search.connect_activate(move |_| choose(selection.selected()));
    search.connect_changed(move |entry| filter.set_search(Some(&entry.text())));
    let keys = gtk::EventControllerKey::new();
    let weak = dialog.downgrade();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(dialog) = weak.upgrade() {
                dialog.close()
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    dialog.add_controller(keys);
    dialog.present();
    list.scroll_to(v.index as u32, gtk::ListScrollFlags::FOCUS, None);
    search.grab_focus();
}
