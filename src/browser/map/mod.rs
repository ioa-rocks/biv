//! Gallery-only map. The points and thumbnails come from the current listing.
//! Panning, zooming and selecting pins never open originals.
mod view;
mod world;
use super::*;
use std::f64::consts::TAU;
use view::{Cluster, Point, View};
use world::World;

#[derive(Default)]
struct Scene {
    world: Option<World>,
    no_gps: usize,
    gps_unchecked: usize,
    view: Option<View>,
    points: Vec<Point>,
    keys: Vec<BrowserImage>,
    selected: Option<BrowserImage>,
    pins: Vec<Cluster>,
}

impl Scene {
    fn draw(&mut self, cr: &cairo::Context, size: Point) -> Result<(), cairo::Error> {
        let view = self
            .view
            .get_or_insert_with(|| View::fit(&self.points, size));
        view.size = size;
        world::ocean(cr);
        cr.paint()?;
        self.pins = view.clusters(&self.points);
        if let Some(world) = &self.world {
            world.paint(cr, *view, &self.pins)?;
        }
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        for pin in &self.pins {
            let active = pin
                .members
                .iter()
                .any(|&i| Some(&self.keys[i]) == self.selected.as_ref());
            let Point(x, y) = pin.pos;
            let n = pin.members.len();
            let radius = if n > 1 { 17. } else { 10. };
            cr.set_source_rgba(0.04, 0.12, 0.2, 0.22);
            cr.arc(x, y + 2., radius + 2., 0., TAU);
            cr.fill()?;
            if active {
                cr.set_source_rgb(0.84, 0.29, 0.10);
            } else {
                cr.set_source_rgb(0.07, 0.32, 0.45);
            }
            cr.arc(x, y, radius, 0., TAU);
            cr.fill_preserve()?;
            cr.set_source_rgb(1., 1., 1.);
            cr.set_line_width(2.5);
            cr.stroke()?;
            if n > 1 {
                let label = if n > 999 {
                    "999+".into()
                } else {
                    n.to_string()
                };
                cr.set_font_size(if n > 99 { 10. } else { 13. });
                let ext = cr.text_extents(&label)?;
                cr.move_to(x - ext.x_advance() / 2., y + ext.height() / 2.);
                cr.show_text(&label)?;
            }
        }
        // Approximate distance at the latitude of the view center.
        let metres_per_pixel = 40_075_017. / view.scale / ((0.5 - view.center.1) * TAU).cosh();
        let target = metres_per_pixel * 90.;
        let decade = 10f64.powf(target.log10().floor());
        let distance = [5., 2., 1.]
            .into_iter()
            .map(|n| n * decade)
            .find(|&m| m <= target)
            .unwrap_or(decade);
        let width = distance / metres_per_pixel;
        let scale = if distance >= 1000. {
            format!("{:.0} km", distance / 1000.)
        } else {
            format!("{distance:.0} m")
        };
        cr.set_font_size(11.);
        let width_text = cr.text_extents(&scale)?.x_advance();
        cr.rectangle(10., size.1 - 33., width + width_text + 26., 23.);
        cr.set_source_rgba(1., 1., 1., 0.82);
        cr.fill()?;
        cr.set_source_rgb(0.15, 0.25, 0.29);
        cr.set_line_width(1.5);
        cr.move_to(18., size.1 - 24.);
        cr.rel_line_to(0., 5.);
        cr.rel_line_to(width, 0.);
        cr.rel_line_to(0., -5.);
        cr.stroke()?;
        cr.move_to(26. + width, size.1 - 18.);
        cr.show_text(&scale)?;
        Ok(())
    }
}

pub(super) struct Panel {
    root: gtk::Box,
    canvas: gtk::DrawingArea,
    summary: gtk::Label,
    clear: gtk::Button,
    scene: RefCell<Scene>,
    restrict: Box<dyn Fn(Option<Vec<BrowserImage>>)>,
}

impl Panel {
    fn new(restrict: impl Fn(Option<Vec<BrowserImage>>) + 'static) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tools.add_css_class("toolbar");
        let summary = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.)
            .margin_start(6)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        summary.add_css_class("heading");
        tools.append(&summary);
        let clear = gtk::Button::builder()
            .label("Show all")
            .visible(false)
            .focus_on_click(false)
            .tooltip_text("Clear pin selection (Esc)")
            .build();
        tools.append(&clear);
        let canvas = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .tooltip_text("Click a pin to filter photos · Drag to pan · Scroll to zoom")
            .build();
        canvas.set_cursor_from_name(Some("grab"));
        let credit = gtk::Label::new(Some("Offline map · Natural Earth"));
        credit.add_css_class("dim-label");
        credit.add_css_class("caption");
        credit.set_margin_top(4);
        credit.set_margin_bottom(4);
        root.append(&tools);
        root.append(&canvas);
        root.append(&credit);
        let panel = Rc::new(Self {
            root,
            canvas,
            summary,
            clear,
            scene: Default::default(),
            restrict: Box::new(restrict),
        });
        for (icon, hint, factor) in [
            ("zoom-out-symbolic", "Zoom out (−)", 0.5),
            ("zoom-in-symbolic", "Zoom in (+)", 2.),
            ("zoom-fit-best-symbolic", "Fit photos (0)", 0.),
        ] {
            let btn = button(icon, hint);
            let weak = Rc::downgrade(&panel);
            btn.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.zoom(factor, None)
                }
            });
            tools.append(&btn);
        }
        let weak = Rc::downgrade(&panel);
        panel.clear.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.choose(None)
            }
        });
        let weak = Rc::downgrade(&panel);
        panel.canvas.set_draw_func(move |_, cr, w, h| {
            if let Some(p) = weak.upgrade() {
                let _ = p.scene.borrow_mut().draw(cr, Point(w as f64, h as f64));
            }
        });
        panel.gestures();
        let weak = Rc::downgrade(&panel);
        glib::spawn_future_local(async move {
            let world = gio::spawn_blocking(World::load).await.ok().flatten();
            if let Some(p) = weak.upgrade() {
                if world.is_none() {
                    credit.set_text("Map unavailable · Update biv-index to show geography")
                }
                p.scene.borrow_mut().world = world;
                p.canvas.queue_draw();
            }
        });
        panel
    }

    fn update_summary(&self, selected: Option<usize>) {
        let scene = self.scene.borrow();
        let text = match selected {
            Some(n) => format!("{n} selected"),
            None if scene.points.is_empty() && scene.no_gps == 0 && scene.gps_unchecked == 0 => {
                "No matching photos".into()
            }
            None => {
                let mut text = format!("{} on map", scene.points.len());
                if scene.no_gps > 0 {
                    text.push_str(&format!(" · {} without GPS", scene.no_gps));
                }
                if scene.gps_unchecked > 0 {
                    text.push_str(&format!(" · {} GPS unchecked", scene.gps_unchecked));
                }
                text
            }
        };
        self.clear.set_visible(selected.is_some());
        self.summary.set_text(&text);
        self.summary.set_tooltip_text(Some(&text));
    }

    fn choose(&self, keys: Option<Vec<BrowserImage>>) {
        self.update_summary(keys.as_ref().map(Vec::len));
        (self.restrict)(keys);
    }

    fn zoom(&self, factor: f64, anchor: Option<Point>) {
        let mut scene = self.scene.borrow_mut();
        if factor == 0. {
            scene.view = None;
        } else if let Some(view) = &mut scene.view {
            view.zoom(
                factor,
                anchor.unwrap_or(Point(view.size.0 / 2., view.size.1 / 2.)),
            );
        }
        self.canvas.queue_draw();
    }

    fn gestures(self: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        let initial = Rc::new(Cell::new(None));
        let weak = Rc::downgrade(self);
        let start = initial.clone();
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(p) = weak.upgrade() {
                start.set(p.scene.borrow().view.map(|v| (v, Point(x, y))));
                p.canvas.set_cursor_from_name(Some("grabbing"));
            }
        });
        let weak = Rc::downgrade(self);
        let start = initial.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if let (Some(p), Some((mut view, _))) = (weak.upgrade(), start.get()) {
                view.pan(dx, dy);
                p.scene.borrow_mut().view = Some(view);
                p.canvas.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, dx, dy| {
            let Some(p) = weak.upgrade() else { return };
            p.canvas.set_cursor_from_name(Some("grab"));
            if dx.hypot(dy) < 4.
                && let Some((_, pos)) = initial.get()
            {
                let keys = {
                    let s = p.scene.borrow();
                    s.pins
                        .iter()
                        .find(|pin| pin.pos.distance(pos) < 20.)
                        .map(|pin| pin.members.iter().map(|&i| s.keys[i].clone()).collect())
                };
                if keys.is_some() || p.clear.is_visible() {
                    p.choose(keys)
                }
            }
        });
        self.canvas.add_controller(drag);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let pointer = Rc::new(Cell::new(None));
        let motion = gtk::EventControllerMotion::new();
        let last = pointer.clone();
        motion.connect_motion(move |_, x, y| last.set(Some(Point(x, y))));
        self.canvas.add_controller(motion);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(p) = weak.upgrade() {
                p.zoom(2f64.powf(-dy.clamp(-1., 1.) * 0.5), pointer.get());
            }
            glib::Propagation::Stop
        });
        self.canvas.add_controller(scroll);
    }
}

impl<S: Source> Browser<S> {
    pub(super) fn map_layout(self: &Rc<Self>) {
        let width = self.split.width();
        if !self.map_button.is_active() {
            if self.map.take().is_some() {
                if width > 0 {
                    self.map_fraction
                        .set(self.split.position() as f64 / width as f64);
                }
                self.split.set_start_child(Some(&self.previews.pane));
                self.split.set_resize_end_child(false);
                let position = self
                    .preview_list_width
                    .get()
                    .map_or(-1, |w| (width - w).max(0));
                self.split.set_position(position);
                if self.tools.subset.take().is_some() {
                    self.filter.changed(gtk::FilterChange::Different);
                    self.empty_message();
                }
            }
            return;
        }
        let weak = Rc::downgrade(self);
        let panel = Panel::new(move |keys| {
            let Some(b) = weak.upgrade() else { return };
            if b.loading.get() {
                return;
            }
            b.tools
                .subset
                .replace(keys.map(|keys| keys.into_iter().collect()));
            b.filter.changed(gtk::FilterChange::Different);
            b.empty_message();
            b.focus_grid();
            b.map_selection();
        });
        // Preview keeps a narrow file list. Map and Tiles share the space
        // equally until the user drags their divider.
        self.preview_list_width.set(
            self.split
                .is_position_set()
                .then(|| width - self.split.position()),
        );
        self.split.set_start_child(Some(&panel.root));
        self.split.set_resize_end_child(true);
        self.split
            .set_position((width as f64 * self.map_fraction.get()).round() as i32);
        self.map.replace(Some(panel));
        self.map_listing();
    }

    pub(super) fn map_listing(&self) {
        let map = self.map.borrow();
        let Some(panel) = map.as_ref() else { return };
        let mut scene = panel.scene.borrow_mut();
        scene.points.clear();
        scene.keys.clear();
        scene.pins.clear();
        scene.view = None;
        scene.no_gps = 0;
        scene.gps_unchecked = 0;
        for object in self.selection.iter::<glib::Object>().flatten() {
            let photo = entry::<S::Id>(&object);
            if let Some(point) = photo.keywords.get(2).and_then(|s| Point::parse(s)) {
                scene.points.push(point);
                scene.keys.push(self.source.image(&photo.id));
            } else if photo.has_cached_preview {
                scene.no_gps += 1;
            } else {
                scene.gps_unchecked += 1;
            }
        }
        drop(scene);
        panel.update_summary(None);
        self.map_selection();
    }

    pub(super) fn map_selection(&self) {
        let map = self.map.borrow();
        let Some(panel) = map.as_ref() else { return };
        let mut scene = panel.scene.borrow_mut();
        scene.selected = self
            .selection
            .selected_item()
            .map(|o| self.source.image(&entry::<S::Id>(&o).id));
        panel.canvas.queue_draw();
    }

    pub(super) fn map_key(&self, key: gdk::Key) -> bool {
        use gdk::Key;
        let Some(panel) = self.map.borrow().clone() else {
            return false;
        };
        match key {
            Key::Escape if panel.clear.is_visible() => panel.choose(None),
            Key::plus | Key::equal | Key::KP_Add => panel.zoom(2., None),
            Key::minus | Key::KP_Subtract => panel.zoom(0.5, None),
            Key::_0 | Key::KP_0 => panel.zoom(0., None),
            _ => return false,
        }
        true
    }
}
