//! Use the host window's empty header bar while browsing. In fullscreen
//! and on hosts with a custom title, keep the controls inside the page.
use super::*;

pub(super) struct Header {
    pub start: gtk::Box,
    pub center: gtk::Box,
    pub end: gtk::Box,
    inline: gtk::CenterBox,
}

impl Header {
    pub fn new() -> Self {
        let inline = gtk::CenterBox::new();
        inline.add_css_class("toolbar");
        Self {
            start: gtk::Box::new(gtk::Orientation::Horizontal, 4),
            center: gtk::Box::new(gtk::Orientation::Horizontal, 2),
            end: gtk::Box::new(gtk::Orientation::Horizontal, 6),
            inline,
        }
    }

    fn place(&self, host: &gtk::HeaderBar, in_title: bool) {
        if in_title == self.inline.center_widget().is_none() {
            return;
        }
        if in_title {
            self.inline.set_start_widget(gtk::Widget::NONE);
            self.inline.set_center_widget(gtk::Widget::NONE);
            self.inline.set_end_widget(gtk::Widget::NONE);
            host.pack_start(&self.start);
            host.set_title_widget(Some(&self.center));
            host.pack_end(&self.end);
        } else {
            host.remove(&self.start);
            host.set_title_widget(gtk::Widget::NONE);
            host.remove(&self.end);
            self.fill_inline();
        }
        self.inline.set_visible(!in_title);
    }

    fn fill_inline(&self) {
        self.inline.set_start_widget(Some(&self.start));
        self.inline.set_center_widget(Some(&self.center));
        self.inline.set_end_widget(Some(&self.end));
    }

    pub fn install(self, page: &gtk::Box, window: &gtk::ApplicationWindow) {
        self.fill_inline();
        page.append(&self.inline);
        let Some(host) = window
            .titlebar()
            .and_downcast::<gtk::HeaderBar>()
            .filter(|bar| bar.title_widget().is_none())
        else {
            return;
        };
        let header = Rc::new(self);
        let listener = Rc::new(RefCell::new(None));
        page.connect_map({
            let header = header.clone();
            let host = host.clone();
            let listener = listener.clone();
            let window = window.downgrade();
            move |_| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                header.place(&host, !window.is_fullscreen());
                let header = header.clone();
                let host = host.clone();
                listener.replace(Some(window.connect_fullscreened_notify(move |window| {
                    header.place(&host, !window.is_fullscreen());
                })));
            }
        });
        let window = window.downgrade();
        page.connect_unmap(move |_| {
            if let Some(window) = window.upgrade()
                && let Some(id) = listener.take()
            {
                window.disconnect(id);
            }
            header.place(&host, false);
        });
    }
}

impl<S: Source> Browser<S> {
    pub(super) fn location(self: &Rc<Self>, location: &S::Id, title: &str) {
        while let Some(child) = self.trail.first_child() {
            self.trail.remove(&child);
        }
        let mut trail = self.source.breadcrumbs(location);
        let current = trail.pop().map(|(_, name)| name);
        for (id, name) in trail {
            let label = gtk::Label::builder()
                .label(&name)
                .max_width_chars(15)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            let link = gtk::Button::builder()
                .focus_on_click(false)
                .child(&label)
                .tooltip_text(&name)
                .build();
            link.add_css_class("flat");
            let weak = Rc::downgrade(self);
            link.connect_clicked(move |_| {
                if let Some(b) = weak.upgrade() {
                    b.navigate(Travel::New, Visit::new(id.clone(), None));
                }
            });
            self.trail.append(&link);
            let arrow = gtk::Image::from_icon_name("go-next-symbolic");
            arrow.add_css_class("dim-label");
            arrow.set_pixel_size(12);
            self.trail.append(&arrow);
        }
        self.title.set_text(current.as_deref().unwrap_or(title));
        self.title.set_tooltip_text(Some(title));
    }
}
