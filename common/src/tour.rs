//! A guided tour of a window: each step dims everything but one part of
//! the window and explains it in a card beside it, with Back and Next.
//!
//! Wrap the window's content with [`Tour::new`], give it steps, and call
//! [`Tour::start`]. The dimming lets clicks through, so people can try
//! each part as they read about it. Header bar widgets can be steps too:
//! they're outlined, and the card points up at them.

use gtk::prelude::*;
use gtk::{cairo, glib, graphene};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const CSS: &str = r#"
.tour-card {
    background: #fbf8ee; color: #1e1e1e; border-radius: 10px; padding: 14px 16px;
    box-shadow: 0 6px 24px rgba(0,0,0,0.45);
}
.tour-card .tour-title { font-weight: 700; font-size: 15px; }
.tour-card .tour-text { font-size: 13px; }
.tour-card .tour-count { color: #6a6a6a; font-size: 12px; }
.tour-card button { padding: 2px 12px; }
.tour-target { outline: 3px solid #f5b942; outline-offset: 2px; }
"#;

/// What a step points at.
pub enum Target {
    /// Nothing: the card sits in the middle.
    Center,
    /// The area covering these widgets is lit.
    Area(Vec<gtk::Widget>),
    /// A widget outside the content (in the header bar): outlined.
    Header(gtk::Widget),
    /// Part of a widget, as (x, y, width, height) in its own coordinates:
    /// for a drawing with several parts, such as a front panel.
    Region(gtk::Widget, (f32, f32, f32, f32)),
}

pub struct Step {
    pub title: String,
    pub text: String,
    pub target: Target,
    /// Run when the step is shown (to open a panel, for example).
    pub enter: Option<Box<dyn Fn()>>,
}

impl Step {
    pub fn new(title: &str, text: &str, target: Target) -> Self {
        Step {
            title: title.into(),
            text: text.into(),
            target,
            enter: None,
        }
    }

    pub fn on_enter(mut self, f: impl Fn() + 'static) -> Self {
        self.enter = Some(Box::new(f));
        self
    }
}

struct Inner {
    overlay: gtk::Overlay,
    shade: gtk::DrawingArea,
    card: gtk::Box,
    title: gtk::Label,
    text: gtk::Label,
    count: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    steps: RefCell<Vec<Step>>,
    index: Cell<Option<usize>>,
    /// The lit area and the card's place, as last laid out.
    spot: Cell<Option<graphene::Rect>>,
    arrow_x: Cell<Option<f32>>,
    placed: Cell<(i32, i32)>,
    outlined: RefCell<Option<gtk::Widget>>,
    on_start: RefCell<Vec<Box<dyn Fn()>>>,
    on_finish: RefCell<Vec<Box<dyn Fn()>>>,
}

/// A tour over one window's content.
#[derive(Clone)]
pub struct Tour(Rc<Inner>);

impl Tour {
    /// Wrap `content` in an overlay for the tour; put the returned
    /// overlay in the window instead of `content`.
    pub fn new(content: &impl IsA<gtk::Widget>) -> (Tour, gtk::Overlay) {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &d,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(content));

        let shade = gtk::DrawingArea::new();
        shade.set_can_target(false);
        shade.set_visible(false);
        overlay.add_overlay(&shade);

        let title = gtk::Label::new(None);
        title.add_css_class("tour-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_focusable(false);
        close.set_tooltip_text(Some("Close the tour (Esc)"));
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        top.append(&title);
        top.append(&close);
        let text = gtk::Label::new(None);
        text.add_css_class("tour-text");
        text.set_wrap(true);
        text.set_max_width_chars(42);
        text.set_xalign(0.0);
        let count = gtk::Label::new(None);
        count.add_css_class("tour-count");
        count.set_hexpand(true);
        count.set_xalign(0.0);
        let back = gtk::Button::with_label("Back");
        let next = gtk::Button::with_label("Next");
        next.add_css_class("suggested-action");
        for b in [&back, &next] {
            b.set_focusable(false);
        }
        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bottom.append(&count);
        bottom.append(&back);
        bottom.append(&next);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("tour-card");
        card.append(&top);
        card.append(&text);
        card.append(&bottom);
        card.set_halign(gtk::Align::Start);
        card.set_valign(gtk::Align::Start);
        card.set_visible(false);
        overlay.add_overlay(&card);

        let tour = Tour(Rc::new(Inner {
            overlay: overlay.clone(),
            shade: shade.clone(),
            card,
            title,
            text,
            count,
            back: back.clone(),
            next: next.clone(),
            steps: RefCell::new(Vec::new()),
            index: Cell::new(None),
            spot: Cell::new(None),
            arrow_x: Cell::new(None),
            placed: Cell::new((-1, -1)),
            outlined: RefCell::new(None),
            on_start: RefCell::new(Vec::new()),
            on_finish: RefCell::new(Vec::new()),
        }));
        {
            let t = tour.clone();
            back.connect_clicked(move |_| t.back());
        }
        {
            let t = tour.clone();
            next.connect_clicked(move |_| t.next());
        }
        {
            let t = tour.clone();
            close.connect_clicked(move |_| t.close());
        }
        {
            let t = Rc::downgrade(&tour.0);
            shade.set_draw_func(move |_, cr, w, h| {
                if let Some(t) = t.upgrade() {
                    draw_shade(cr, w as f64, h as f64, t.spot.get(), t.arrow_x.get());
                }
            });
        }
        {
            // Keep the spot and card in place as the layout changes.
            let t = Rc::downgrade(&tour.0);
            overlay.add_tick_callback(move |_, _| match t.upgrade() {
                Some(t) => {
                    if t.index.get().is_some() {
                        Tour(t).layout();
                    }
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
        }
        (tour, overlay)
    }

    pub fn set_steps(&self, steps: Vec<Step>) {
        *self.0.steps.borrow_mut() = steps;
    }

    /// Run before the first step (to remember what the tour changes).
    pub fn connect_start(&self, f: impl Fn() + 'static) {
        self.0.on_start.borrow_mut().push(Box::new(f));
    }

    /// Run when the tour ends, finished or closed.
    pub fn connect_finish(&self, f: impl Fn() + 'static) {
        self.0.on_finish.borrow_mut().push(Box::new(f));
    }

    /// While the tour is open, the arrow keys step through it and Esc
    /// closes it, ahead of the window's own keys.
    pub fn take_keys(&self, window: &impl IsA<gtk::Window>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let t = self.clone();
        keys.connect_key_pressed(move |_, keyval, _, _| {
            use gtk::gdk::Key as K;
            if !t.is_active() {
                return glib::Propagation::Proceed;
            }
            match keyval {
                K::Escape => t.close(),
                K::Right => t.next(),
                K::Left => t.back(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.as_ref().add_controller(keys);
    }

    /// Start the tour by itself the first time `machine` opens, and
    /// remember that it has been seen once it ends. Call after the window
    /// is shown.
    pub fn first_run(&self, machine: &str) {
        let name = machine.to_string();
        self.connect_finish(move || mark_seen(&name));
        if !seen_marker(machine).exists() {
            let t = self.clone();
            glib::idle_add_local_once(move || t.start());
        }
    }

    pub fn is_active(&self) -> bool {
        self.0.index.get().is_some()
    }

    /// The step shown, as (index, count, title).
    pub fn current(&self) -> Option<(usize, usize, String)> {
        let i = self.0.index.get()?;
        let steps = self.0.steps.borrow();
        Some((i, steps.len(), steps[i].title.clone()))
    }

    pub fn start(&self) {
        if self.0.steps.borrow().is_empty() {
            return;
        }
        if !self.is_active() {
            for f in self.0.on_start.borrow().iter() {
                f();
            }
        }
        self.show(0);
    }

    pub fn next(&self) {
        match self.0.index.get() {
            Some(i) if i + 1 < self.0.steps.borrow().len() => self.show(i + 1),
            Some(_) => self.close(),
            None => {}
        }
    }

    pub fn back(&self) {
        if let Some(i) = self.0.index.get()
            && i > 0
        {
            self.show(i - 1);
        }
    }

    pub fn close(&self) {
        if self.0.index.take().is_none() {
            return;
        }
        self.unoutline();
        self.0.shade.set_visible(false);
        self.0.card.set_visible(false);
        for f in self.0.on_finish.borrow().iter() {
            f();
        }
    }

    fn unoutline(&self) {
        if let Some(w) = self.0.outlined.take() {
            w.remove_css_class("tour-target");
        }
    }

    fn show(&self, i: usize) {
        let t = &self.0;
        t.index.set(Some(i));
        {
            let steps = t.steps.borrow();
            let s = &steps[i];
            t.title.set_text(&s.title);
            t.text.set_text(&s.text);
            t.count.set_text(&format!("{} of {}", i + 1, steps.len()));
            t.back.set_sensitive(i > 0);
            t.next
                .set_label(if i + 1 == steps.len() { "Done" } else { "Next" });
            self.unoutline();
            if let Target::Header(w) = &s.target {
                w.add_css_class("tour-target");
                *t.outlined.borrow_mut() = Some(w.clone());
            }
        }
        // `enter` may change the layout (open a panel); run it with the
        // steps released, in case it calls back into the tour.
        let enter = t.steps.borrow_mut()[i].enter.take();
        if let Some(f) = &enter {
            f();
        }
        t.steps.borrow_mut()[i].enter = enter;
        t.shade.set_visible(true);
        t.card.set_visible(true);
        t.placed.set((-1, -1));
        self.layout();
    }

    /// Light the step's target and put the card beside it.
    fn layout(&self) {
        let t = &self.0;
        let Some(i) = t.index.get() else { return };
        let (w, h) = (t.overlay.width() as f32, t.overlay.height() as f32);
        if w <= 0.0 {
            return;
        }
        // measure() counts margins, and the margins are how the card is
        // placed: take them off, or the size depends on the last place and
        // the card hops back and forth between two spots.
        let c = &t.card;
        let (_, full_w, _, _) = c.measure(gtk::Orientation::Horizontal, -1);
        let cw = full_w - c.margin_start() - c.margin_end();
        // the height at the width the card gets: at its narrowest the text
        // wraps more and the card measures taller than it's drawn
        let (_, ch, _, _) = c.measure(gtk::Orientation::Vertical, full_w);
        let ch = ch - c.margin_top() - c.margin_bottom();
        let (cw, ch) = (cw as f32, ch as f32);
        let steps = t.steps.borrow();
        let bounds = |ws: &[gtk::Widget]| {
            ws.iter()
                .filter(|w| w.is_visible())
                .filter_map(|x| x.compute_bounds(&t.overlay))
                // a panel just opened has no size until it's laid out
                .filter(|r| r.width() > 0.0 && r.height() > 0.0)
                .reduce(|a, b| a.union(&b))
        };
        let area = |target: &Target| match target {
            Target::Area(ws) => bounds(ws),
            Target::Region(widget, (x, y, rw, rh)) if widget.is_visible() => widget
                .compute_point(&t.overlay, &graphene::Point::new(*x, *y))
                .map(|p| graphene::Rect::new(p.x(), p.y(), *rw, *rh)),
            _ => None,
        };
        let clamp_x = |x: f32| x.clamp(10.0, (w - cw - 10.0).max(10.0));
        let (spot, arrow, pos) = match &steps[i].target {
            Target::Center => (None, None, ((w - cw) / 2.0, (h - ch) / 2.0)),
            Target::Header(widget) => {
                let x = widget
                    .compute_bounds(&t.overlay)
                    .map(|r| r.x() + r.width() / 2.0)
                    .unwrap_or(w / 2.0);
                (None, Some(x), (clamp_x(x - cw / 2.0), 18.0))
            }
            Target::Area(_) | Target::Region(..) => match area(&steps[i].target) {
                None => (None, None, ((w - cw) / 2.0, (h - ch) / 2.0)),
                Some(r) => {
                    let r = r.inset_r(-8.0, -8.0);
                    let gap = 14.0;
                    let cx = clamp_x(r.x() + r.width() / 2.0 - cw / 2.0);
                    let pos = if r.y() + r.height() + gap + ch <= h - 6.0 {
                        (cx, r.y() + r.height() + gap)
                    } else if r.y() - gap - ch >= 6.0 {
                        (cx, r.y() - gap - ch)
                    } else if r.x() + r.width() + gap + cw <= w - 6.0 {
                        (
                            r.x() + r.width() + gap,
                            (r.y()).clamp(6.0, (h - ch - 6.0).max(6.0)),
                        )
                    } else if r.x() - gap - cw >= 6.0 {
                        (
                            r.x() - gap - cw,
                            (r.y()).clamp(6.0, (h - ch - 6.0).max(6.0)),
                        )
                    } else {
                        ((w - cw) / 2.0, (h - ch - 10.0).max(6.0))
                    };
                    (Some(r), None, pos)
                }
            },
        };
        drop(steps);
        let place = (pos.0.round() as i32, pos.1.round() as i32);
        if place != t.placed.get() {
            t.placed.set(place);
            t.card.set_margin_start(place.0.max(0));
            t.card.set_margin_top(place.1.max(0));
        }
        let same = |a: Option<graphene::Rect>, b: Option<graphene::Rect>| match (a, b) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        };
        if !same(spot, t.spot.get()) || arrow != t.arrow_x.get() {
            t.spot.set(spot);
            t.arrow_x.set(arrow);
            t.shade.queue_draw();
        }
    }
}

/// Dim everything but `spot`; with `arrow_x`, point up at a header
/// widget instead.
fn draw_shade(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    spot: Option<graphene::Rect>,
    arrow_x: Option<f32>,
) {
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.rectangle(0.0, 0.0, w, h);
    let rounded = |cr: &cairo::Context, r: &graphene::Rect| {
        let (x, y, rw, rh) = (
            r.x() as f64,
            r.y() as f64,
            r.width() as f64,
            r.height() as f64,
        );
        let rad = 10.0_f64.min(rw / 2.0).min(rh / 2.0);
        cr.new_sub_path();
        cr.arc(x + rw - rad, y + rad, rad, -90f64.to_radians(), 0.0);
        cr.arc(x + rw - rad, y + rh - rad, rad, 0.0, 90f64.to_radians());
        cr.arc(
            x + rad,
            y + rh - rad,
            rad,
            90f64.to_radians(),
            180f64.to_radians(),
        );
        cr.arc(
            x + rad,
            y + rad,
            rad,
            180f64.to_radians(),
            270f64.to_radians(),
        );
        cr.close_path();
    };
    if let Some(r) = &spot {
        rounded(cr, r);
    }
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    cr.fill().ok();
    if let Some(r) = &spot {
        rounded(cr, r);
        cr.set_source_rgb(0.96, 0.73, 0.26);
        cr.set_line_width(3.0);
        cr.stroke().ok();
    }
    if let Some(x) = arrow_x {
        let x = x as f64;
        cr.move_to(x, 2.0);
        cr.line_to(x - 11.0, 19.0);
        cr.line_to(x + 11.0, 19.0);
        cr.close_path();
        cr.set_source_rgb(0.984, 0.973, 0.933);
        cr.fill().ok();
    }
}

/// A file that records that someone has seen a machine's tour, so it
/// starts by itself only once.
pub fn seen_marker(machine: &str) -> PathBuf {
    glib::user_config_dir()
        .join("gtk-rust-retro")
        .join(format!("{machine}-tour-seen"))
}

pub fn mark_seen(machine: &str) {
    let p = seen_marker(machine);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(p, "").ok();
}
