//! PDF pointer gestures for text selection, drawing, erasing and the Select tool's lasso, picks
//! and handles. Choose tools by input device and handle stylus dots.

use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

use super::PdfView;
use crate::pdf::geometry::page_at;
use crate::pdf::protocol::{NamedInk, NamedPicture, Pass, fresh_id};
use crate::pdf::tools::{
    HANDLE, Hand, Handle, Lasso, Mode, PICK_RADIUS, Picked, Selection, Stroke, clamp_move,
    clamp_onto, drag_matrix, drag_of, handle_at, lock_axis, on_knob, rotate_handle, shape_of, snap,
    snap_angle, turn_matrix, width_of,
};
use crate::pdf::{Span, Unit};
use crate::scrollable::edge_speed;

impl PdfView {
    /// The pointer's controllers: hover, a drag that selects, draws, erases or adjusts by the
    /// tool in hand, and a click that follows a link or, on the strip, goes to a page.
    pub(super) fn wire_gestures(&self) {
        let obj = self.clone();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak]
            obj,
            move |motion, x, y| {
                obj.imp().over.set(Some((x, y)));
                let hand = hand_of(motion);
                obj.show_dot(hand);
                obj.note_hand(hand);
                obj.hover(x, y);
                let handler = obj.imp().on_motion.borrow();
                if let Some(f) = handler.as_ref() {
                    f(&obj, x, y);
                }
            }
        ));
        motion.connect_leave(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().over.set(None)
        ));
        obj.add_controller(motion);

        // Dragging over the page selects the text under it. Claimed on the first motion
        // rather than on the press, so a plain click still reaches the link handler below.
        // A finger's drag is never claimed here: the scrolled window's own touch drag takes
        // it past GTK's drag threshold and pans, kinetically, and its long press stops that.
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak]
            obj,
            move |gesture, x, y| {
                obj.imp().drag_from.set(Some((x, y)));
                obj.imp().drag_scroll.set(obj.scroll_offset());
                obj.imp().held.set(false);
                obj.imp().moved.set(false);
                obj.imp().reach.set(None);
                let hand = hand_of(gesture);
                obj.imp().drag_hand.set(hand);
                obj.note_hand(hand);
                // A pen or an eraser claims the sequence at once, unlike a selection, which
                // waits to see whether the pointer moves: a stroke that let the scrolled
                // window have the first few pixels would scroll the page under the hand.
                let mode = obj.effective_mode(gesture);
                // A few pixels of travel is a click with a shaky hand, not a selection, and a
                // tool's click may travel a little more with a pen, which wobbles as it lands.
                obj.imp().slop.set(match mode {
                    None | Some(Mode::Read) => 3.0,
                    Some(_) => crate::widgets::click_slop(gesture),
                });
                // A press on a handle moves that end, whatever pressed, unless it draws: claimed
                // at once, so the scrolled window does not pan that touch nor a long press start
                // a selection of its own. A mouse press anywhere else puts the handles away.
                if matches!(mode, None | Some(Mode::Read)) && obj.take_grip(x, y, hand) {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    return obj.imp().drag_mode.set(None);
                }
                if hand == Hand::Mouse {
                    obj.show_handles(false);
                }
                obj.imp().drag_mode.set(mode);
                let Some(mode) = mode else {
                    return;
                };
                match mode {
                    Mode::Read => {}
                    // Typing into a box the tab opens, or into a text of ours under the press.
                    Mode::Text => {
                        let Some((page, _, _)) = obj.page_point(x, y) else {
                            return;
                        };
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        let at = obj.point_on(page, x, y);
                        let texts = obj.imp().texts.borrow();
                        let hit = (texts.get(&page).into_iter().flatten())
                            .find(|(_, t)| t.bounds.contains(at))
                            .cloned();
                        drop(texts);
                        if let Some(f) = obj.imp().on_type.borrow().as_ref() {
                            f(page, at, hit);
                        }
                    }
                    mode if mode.draws() => {
                        let Some((page, _, _)) = obj.page_point(x, y) else {
                            return;
                        };
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        let at = obj.point_on(page, x, y);
                        obj.imp().strokes.borrow_mut().push(Stroke {
                            page,
                            points: vec![at],
                            tool: mode,
                            done: false,
                        });
                    }
                    // Claimed at once, as a pen's stroke is: a lasso is drawn from the press.
                    Mode::Select => {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        let state = gesture.current_event_state();
                        obj.select_press(x, y, state.contains(crate::platform::PRIMARY_MODIFIER));
                    }
                    _ => {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        obj.imp().erasing.set(None);
                        obj.imp().erased.set(false);
                        obj.erase_at(x, y);
                    }
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak]
            obj,
            move |gesture, dx, dy| {
                let imp = obj.imp();
                let slop = imp.slop.get();
                if dx.abs() >= slop || dy.abs() >= slop {
                    imp.moved.set(true);
                }
                let shift = (gesture.current_event_state()).contains(gdk::ModifierType::SHIFT_MASK);
                obj.drag_to(Some(gesture), dx, dy, shift);
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak]
            obj,
            move |drag, dx, dy| {
                obj.loupe(None);
                let from = obj.imp().drag_from.replace(None);
                let held = obj.imp().held.replace(false);
                obj.imp().reach.set(None);
                // Within the few pixels a click is allowed, more for a pen's tool, unless it went
                // further and came back.
                let slop = obj.imp().slop.get();
                let moved = obj.imp().moved.replace(false) || dx.abs() >= slop || dy.abs() >= slop;
                // A handle let go is no click, however little it moved.
                if obj.drop_grip() {
                    return;
                }
                let mode = obj.imp().drag_mode.get();
                // The pages an eraser drag changed are read again now it is over.
                if obj.imp().erasing.take().is_some()
                    && let Some(f) = obj.imp().on_erased.borrow().as_ref()
                {
                    f();
                }
                if mode == Some(Mode::Select) {
                    // Ctrl for a copy.
                    let state = drag.current_event_state();
                    return obj
                        .select_release(moved, state.contains(crate::platform::PRIMARY_MODIFIER));
                }
                if mode == Some(Mode::Text) {
                    return;
                }
                if let Some(mode) = mode.filter(|m| m.draws()) {
                    let mut strokes = obj.imp().strokes.borrow_mut();
                    // A click in a shape mode is no shape, and leaves nothing behind waiting
                    // for a tile that will never carry it.
                    let click = matches!(strokes.last(), Some(s) if !s.done && mode.shapes()
                        && shape_of(mode, s.points[0], s.points[s.points.len() - 1]).is_none());
                    if click {
                        strokes.pop();
                    }
                    // The stroke stays painted until a tile carries it, so the page never
                    // blinks between the hand letting go and pdfium answering.
                    let finished = match strokes.last_mut() {
                        Some(stroke) if !stroke.done => {
                            stroke.done = true;
                            Some((stroke.page, stroke.points.clone()))
                        }
                        _ => None,
                    };
                    drop(strokes);
                    #[cfg(feature = "bench")]
                    if let Some((_, points)) = &finished {
                        obj.imp().drawn.set(obj.imp().drawn.get() + points.len());
                    }
                    if let Some((page, points)) = finished
                        && let Some(f) = obj.imp().on_ink.borrow().as_ref()
                    {
                        f(page, points);
                    }
                    return;
                }
                // Within the same few pixels the update handler calls a shaky hand rather than a
                // selection, what is left is a click, and a click can be on a highlight. A long
                // press is none, nor a touch a pinch took: a denial leaves its state, and a
                // cancel forgot where the drag began.
                let taken = drag.current_sequence().is_some_and(|sequence| {
                    drag.sequence_state(&sequence) == gtk::EventSequenceState::Denied
                });
                if let Some((x, y)) = from
                    && !moved
                    && !held
                    && !taken
                    && !obj.imp().thumbnails.get()
                {
                    // A finger's press waited to be known as a tap: a touch that pans has not
                    // pressed the link under it.
                    if mode.is_none()
                        && let Some(f) = obj.imp().on_pressed.borrow().as_ref()
                    {
                        f(&obj, x, y);
                    }
                    // Not where a link pressed has led.
                    if !obj.imp().linked.get()
                        && let Some(f) = obj.imp().on_clicked.borrow().as_ref()
                    {
                        f(&obj, x, y, drag.current_event_state());
                    }
                }
            }
        ));
        drag.connect_cancel(glib::clone!(
            #[weak]
            obj,
            move |_, _| {
                obj.imp().drag_from.set(None);
                obj.imp().reach.set(None);
                obj.drop_grip();
                obj.loupe(None);
            }
        ));
        obj.add_controller(drag);

        // A finger held still selects from where it is held, as on a phone: the scrolled
        // window's own long press stops its drag from panning that touch, and this one lets
        // the drag above select.
        let hold = gtk::GestureLongPress::new();
        hold.set_touch_only(true);
        hold.connect_pressed(glib::clone!(
            #[weak]
            obj,
            move |_, _, _| obj.imp().held.set(true)
        ));
        obj.add_controller(hold);

        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak]
            obj,
            move |gesture, presses, x, y| {
                obj.grab_focus();
                // A press that followed a link ends its click: the rest of a double or triple
                // click does nothing where the link led ([`PdfView::end_click`]).
                if presses == 1 {
                    obj.imp().linked.set(false);
                } else if obj.imp().linked.get() {
                    if presses >= 3 {
                        gesture.reset();
                    }
                    return;
                }
                // A double click selects the word under it and a triple click the line, and a
                // drag on from either grows by words or lines; a fourth press starts over, as
                // in GTK's text view.
                let unit = match presses {
                    1 => Unit::Char,
                    2 => Unit::Word,
                    _ => Unit::Line,
                };
                obj.imp().unit.set(unit);
                // While a pen is out, a press is the start of a mark, not a link to follow; a
                // finger's may be the start of a pan, and waits to be a tap (`drag-end`).
                if obj.effective_mode(gesture) != Some(Mode::Read) {
                    return;
                }
                match gesture.current_button() {
                    // A press on a handle keeps the selection it moves.
                    1 if obj.imp().thumbnails.get() || obj.grip_at(x, y).is_some() => {}
                    1 if unit != Unit::Char => obj.select_between(x, y, x, y),
                    1 => {
                        let handler = obj.imp().on_pressed.borrow();
                        if let Some(f) = handler.as_ref() {
                            f(&obj, x, y);
                        }
                    }
                    _ => {}
                }
                if presses >= 3 {
                    gesture.reset();
                }
            }
        ));
        obj.add_controller(click);

        // A key, or the keyboard going elsewhere, puts the handles away, as GTK's text views do,
        // and the keyboard coming or going paints the current match again in the selection's
        // colour for where it is.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, _, _| {
                obj.show_handles(false);
                glib::Propagation::Proceed
            }
        ));
        obj.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak]
            obj,
            move |_| obj.queue_draw()
        ));
        focus.connect_leave(glib::clone!(
            #[weak]
            obj,
            move |_| {
                obj.show_handles(false);
                obj.queue_draw();
            }
        ));
        obj.add_controller(focus);
    }

    /// What a press means, by what pressed and the tool in hand (`tools::drag_of`): `None` for
    /// a finger, which moves the page. A mouse draws while nothing but a mouse is plugged in;
    /// with a pen attached the hand selects, unless the preference says otherwise.
    fn effective_mode(&self, controller: &impl IsA<gtk::EventController>) -> Option<Mode> {
        let mouse_draws = self.imp().style.borrow().mouse || !stylus_attached();
        drag_of(self.imp().mode.get(), hand_of(controller), mouse_draws)
    }

    /// The drag under way has gone `(dx, dy)` from its press, with Shift held or not: a report of
    /// `gesture`, or with none a frame of [`Self::edge_scroll`] taking the drag up again as the
    /// page moves under a pointer at rest. What is dragged goes to the page under the pointer,
    /// however far the view has scrolled since the press.
    fn drag_to(&self, gesture: Option<&gtk::GestureDrag>, dx: f64, dy: f64, shift: bool) {
        let imp = self.imp();
        if imp.grip.get().is_some() {
            self.drag_grip(dx, dy);
            return self.edge_scroll(dx, dy, shift);
        }
        let Some((x, y)) = imp.drag_from.get() else {
            return;
        };
        // A finger's drag is a selection once a long press has made it one, and until then the
        // scrolled window's to pan.
        let held = imp.held.get().then_some(Mode::Read);
        let Some(mode) = imp.drag_mode.get().or(held) else {
            return;
        };
        // The positions GDK merged into the report, which a frame of the scroll has none of.
        let history = || gesture.map(|g| merged(g, self)).unwrap_or_default();
        match mode {
            Mode::Text => {}
            Mode::Read => {
                // A shaky click is no selection, nor a drag on from a press that followed a
                // link. And the strip selects nothing: a drag there moves the page, which is
                // its drag source's to claim (`organize.rs`).
                if !imp.moved.get() || imp.thumbnails.get() || imp.linked.get() {
                    return;
                }
                if let Some(gesture) = gesture {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                // It runs from the text pressed, wherever the view has scrolled that to.
                let (sx, sy) = self.scrolled();
                self.drag_select((x - sx, y - sy), (x + dx, y + dy), imp.drag_hand.get());
                self.edge_scroll(dx, dy, shift);
            }
            mode if mode.draws() => {
                // The page is whichever one the stroke began on: a hand that runs over the edge
                // keeps drawing on the paper it started on.
                let page = match imp.strokes.borrow().last() {
                    Some(stroke) if !stroke.done => stroke.page,
                    _ => return,
                };
                let at = self.point_on(page, x + dx, y + dy);
                let merged: Vec<(f32, f32)> = match mode.shapes() {
                    true => Vec::new(),
                    false => (history().into_iter())
                        .map(|(x, y)| self.point_on(page, x, y))
                        .collect(),
                };
                if let Some(stroke) = imp.strokes.borrow_mut().last_mut()
                    && !stroke.done
                {
                    // A shape is its two ends, the press and wherever the hand is.
                    if mode.shapes() {
                        let anchor = stroke.points[0];
                        stroke.points.truncate(1);
                        // With Shift a line keeps to steps of 15°, on the paper.
                        let size = self.page_size(page).unwrap_or((f32::MAX, f32::MAX));
                        let on_paper =
                            |(x, y): (f32, f32)| (x.clamp(0.0, size.0), y.clamp(0.0, size.1));
                        stroke.points.push(match mode {
                            Mode::Line if shift => on_paper(snap_angle(anchor, at)),
                            Mode::Line => snap(anchor, at),
                            _ => at,
                        });
                    } else {
                        stroke.points.extend(merged);
                        stroke.points.push(at);
                    }
                }
                self.queue_draw();
                self.edge_scroll(dx, dy, shift);
            }
            Mode::Select => {
                self.select_drag(dx, dy, shift, &history());
                self.edge_scroll(dx, dy, shift);
            }
            _ => self.erase_at(x + dx, y + dy),
        }
    }

    /// Scroll the view a frame at a time while a drag that has gone `(dx, dy)` from its press,
    /// with Shift held or not, rests near its edge or past it, as a diagram's canvas does
    /// (`scrollable::edge_speed`), taking the drag up again each frame. Only once it is a drag,
    /// so a click near the edge scrolls nothing.
    fn edge_scroll(&self, dx: f64, dy: f64, shift: bool) {
        let imp = self.imp();
        if !imp.moved.get() {
            return;
        }
        imp.reach.set(Some(((dx, dy), shift)));
        if imp.ticking.replace(true) {
            return;
        }
        self.add_tick_callback(|view, _| {
            let imp = view.imp();
            let (Some(((dx, dy), shift)), Some((x, y))) = (imp.reach.get(), imp.drag_from.get())
            else {
                imp.ticking.set(false);
                return glib::ControlFlow::Break;
            };
            let (w, h) = (f64::from(view.width()), f64::from(view.height()));
            let by = (edge_speed(x + dx, w, EDGE), edge_speed(y + dy, h, EDGE));
            let from = view.scroll_offset();
            imp.scroll.set_scroll(view.kept_to_page(from, by));
            // At rest away from the edge, or as far as it may scroll.
            if view.scroll_offset() == from {
                imp.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            view.drag_to(None, dx, dy, shift);
            glib::ControlFlow::Continue
        });
    }

    /// The view's scroll `from` moved on `by`, for a drag that keeps to its page, a lasso, a
    /// Select stretch or turn or a stroke, only until that page's edge is in view: past it, what
    /// is dragged would stop at the edge and the pointer go on without it.
    fn kept_to_page(&self, (sx, sy): (f64, f64), (bx, by): (f64, f64)) -> (f64, f64) {
        let imp = self.imp();
        let lasso = imp.lasso.borrow().as_ref().map(|l| l.page);
        // A move carries what is held onto the page it is dragged to (`carried`).
        let held = || {
            let picked = imp.picked.borrow();
            let s = picked.as_ref()?;
            s.handle.filter(|h| *h != Handle::Move).map(|_| s.page)
        };
        let stroke = || (imp.strokes.borrow().last()).and_then(|s| (!s.done).then_some(s.page));
        let page = lasso.or_else(held).or_else(stroke);
        let Some(r) = page.and_then(|page| imp.layout.borrow().pages.get(page).copied()) else {
            return (sx + bx, sy + by);
        };
        // Towards the end until the page's far edge meets the view's, towards the start until
        // its near edge does, and never back from where it is.
        let keep = |s: f64, by: f64, start: f32, length: f32, view: f64| match by > 0.0 {
            true => (s + by).min((f64::from(start + length) - view).max(s)),
            false => (s + by).max(f64::from(start).min(s)),
        };
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        (keep(sx, bx, r.x, r.w, w), keep(sy, by, r.y, r.h, h))
    }

    /// How far the view has scrolled since the drag under way began, which has moved its press in
    /// the view's coordinates.
    fn scrolled(&self) -> (f64, f64) {
        let ((ox, oy), (px, py)) = (self.scroll_offset(), self.imp().drag_scroll.get());
        (ox - px, oy - py)
    }

    /// Under a stylus with a tool in hand the pointer is a dot where the ink will go; under
    /// anything else it is the arrow a tool shows. Set only when that changes: a cursor per event
    /// of travel is what the link hover avoids too.
    fn show_dot(&self, hand: Hand) {
        let pen = matches!(hand, Hand::Pen { .. });
        let dot = self.imp().mode.get() != Mode::Read && pen;
        if self.imp().dot.replace(dot) == dot {
            return;
        }
        match (dot, self.imp().mode.get()) {
            (true, _) => self.set_cursor(Some(&dot_cursor())),
            (false, Mode::Text) => self.set_cursor_from_name(Some("text")),
            (false, _) => self.set_cursor_from_name(Some("default")),
        }
    }

    /// Tell the tab when the pen's eraser end comes to the page, and when another hand does after
    /// it, so the ring shows the eraser while that end is in use. Its hover is enough: GTK hands a
    /// widget no proximity events, but a stylus in the air moves the pointer with its tool, on
    /// Wayland in the same frame as its proximity, before it touches.
    fn note_hand(&self, hand: Hand) {
        let eraser = hand == Hand::Pen { eraser: true };
        if self.imp().eraser.replace(eraser) != eraser
            && let Some(f) = self.imp().on_eraser.borrow().as_ref()
        {
            f(eraser);
        }
    }

    /// As though the pen's eraser end, or its tip, had come to the page, which no stylus under
    /// Xvfb can.
    #[cfg(feature = "bench")]
    pub fn bench_pen(&self, eraser: bool) {
        self.note_hand(Hand::Pen { eraser });
    }

    /// As though a stylus were on the seat, or none again, which Xvfb never has.
    #[cfg(feature = "bench")]
    pub fn bench_stylus(&self, attached: bool) {
        BENCH_STYLUS.set(attached);
    }

    /// The Select tool's press. The rotate ring, a corner or an edge of what it holds takes hold
    /// of all of it, and so does a press on one of its items or anywhere in their box, a drag
    /// moving or with Ctrl copying all that is held, and a Ctrl+click on an item held letting go
    /// of it. Anywhere else starts a lasso, which with Ctrl adds to what is held, and a click on a
    /// stroke, a text or a picture not held picks it, alone or with Ctrl added.
    fn select_press(&self, x: f64, y: f64, ctrl: bool) {
        let Some((page, at)) = self.nearest_page_point(x, y) else {
            return;
        };
        let handle = self.handle_under(x, y);
        let hit = self.pick_at(page, at);
        self.imp().let_go.set(None);
        let mut picked = self.imp().picked.borrow_mut();
        let held = |id: u32| {
            (picked.as_ref().filter(|s| s.page == page))
                .is_some_and(|s| s.items.iter().any(|item| item.id == id))
        };
        let grab = match (handle, hit, ctrl) {
            (Some(h), _, false) if h != Handle::Move => Some(h),
            (_, Some(item), true) if held(item.id) => {
                self.imp().let_go.set(Some(item.id));
                Some(Handle::Move)
            }
            (_, Some(item), _) if held(item.id) => Some(Handle::Move),
            (Some(Handle::Move), None, false) => Some(Handle::Move),
            // Only what is held moves (user decision 2026-11-18).
            (_, click, add) => {
                let lasso = Lasso {
                    page,
                    points: vec![at],
                    add,
                    click,
                };
                self.imp().lasso.replace(Some(lasso));
                None
            }
        };
        if picked.as_ref().is_some_and(|s| s.items.is_empty()) {
            *picked = None;
        }
        if let Some(s) = picked.as_mut() {
            s.handle = grab;
            s.matrix = accent_core::pdf::IDENTITY;
            s.onto = s.page;
        }
        drop(picked);
        self.picked_changed();
    }

    /// Pick the stroke or text of ours at this point of the view, unless the Select tool holds it
    /// already: what a secondary click does before its menu offers the commands.
    pub fn pick_under(&self, x: f64, y: f64) {
        let Some((page, at)) = self.nearest_page_point(x, y) else {
            return;
        };
        let Some(item) = self.pick_at(page, at) else {
            return;
        };
        let held = (self.imp().picked.borrow().as_ref())
            .is_some_and(|s| s.page == page && s.items.iter().any(|i| i.id == item.id));
        if !held {
            self.imp()
                .picked
                .replace(Some(Selection::of(page, vec![item])));
            self.picked_changed();
        }
    }

    /// Which handle of what the Select tool holds is under this point of the view: its rotate
    /// ring first, then a corner, an edge or its middle. Texts alone have only their middle.
    fn handle_under(&self, x: f64, y: f64) -> Option<Handle> {
        let picked = self.imp().picked.borrow();
        let s = picked.as_ref()?;
        let scale = self.imp().layout.borrow().scale;
        let grip = HANDLE / scale;
        // Measured on the selection's page, wherever the pointer is: the ring may stand off it.
        let at = self.on_page(s.page, x, y)?;
        let b = s.bounds();
        let (rx, ry) = rotate_handle(b, scale);
        if !s.moves_only() && (at.0 - rx).hypot(at.1 - ry) <= grip {
            return Some(Handle::Rotate);
        }
        let handle = handle_at(b, at, grip)?;
        // An edge gives way, away from its knob, to what lies along it: a press on a stroke
        // there takes the stroke.
        let taken = !on_knob(b, handle, at, grip) && self.pick_at(s.page, at).is_some();
        Some(if s.moves_only() || taken {
            Handle::Move
        } else {
            handle
        })
    }

    /// The stroke, text or picture of ours at `at` on `page`: a stroke whose edge is within
    /// [`PICK_RADIUS`] of it, the topmost first, then a text whose box holds it, then a picture,
    /// so ink over a picture stays within reach. A circle's empty middle is no part of the
    /// circle, so a press there starts a lasso.
    fn pick_at(&self, page: usize, at: (f32, f32)) -> Option<Picked> {
        let (inks, texts) = (self.imp().inks.borrow(), self.imp().texts.borrow());
        let pictures = self.imp().pictures.borrow();
        let inks = inks.get(&page).map(Vec::as_slice).unwrap_or_default();
        let texts = texts.get(&page).map(Vec::as_slice).unwrap_or_default();
        let pictures = pictures.get(&page).map(Vec::as_slice).unwrap_or_default();
        let on = |(_, ink): &&NamedInk| {
            let reach = PICK_RADIUS + ink.style.width / 2.0;
            ink.bounds.grow(reach).contains(at) && accent_core::pdf::hit(&ink.points, at, reach)
        };
        // A turned picture's corners are no part of it: a dot inside its outline is.
        let inside = |(_, p): &&NamedPicture| {
            let outline = accent_core::pdf::picture_corners(p.place);
            p.bounds.contains(at) && accent_core::pdf::lassoed(&[at], &outline)
        };
        (inks.iter().rev().find(on).map(Picked::stroke))
            .or_else(|| {
                let text = texts.iter().rev().find(|(_, t)| t.bounds.contains(at));
                text.map(Picked::text)
            })
            .or_else(|| pictures.iter().rev().find(inside).map(Picked::picture))
    }

    /// The drag so far, `(dx, dy)` from its press: the lasso drawn on through the positions
    /// `merged` into the report, or what the Select tool holds moved, stretched or turned once it
    /// is a drag, `snap` (Shift) turning in steps of 15° and keeping a move to the axis it goes
    /// furthest along. A move stops at the page's edge.
    fn select_drag(&self, dx: f64, dy: f64, snap: bool, merged: &[(f64, f64)]) {
        let Some((x, y)) = self.imp().drag_from.get() else {
            return;
        };
        if let Some(lasso) = self.imp().lasso.borrow_mut().as_mut() {
            let page = lasso.page;
            let merged = merged.iter().filter_map(|&(x, y)| self.on_page(page, x, y));
            lasso.points.extend(merged);
            lasso.points.extend(self.on_page(page, x + dx, y + dy));
            self.queue_draw();
            return;
        }
        // A press moves nothing until it is a drag, however a pen's tap wobbles (user decision
        // 2026-11-19), and shows nothing moved either.
        if !self.imp().moved.get() {
            return;
        }
        // From the press where the view shows it now, its scroll since taken into the drag.
        let (sx, sy) = self.scrolled();
        let (x, y, dx, dy) = (x - sx, y - sy, dx + sx, dy + sy);
        let scale = self.imp().layout.borrow().scale;
        if let Some(s) = self.imp().picked.borrow_mut().as_mut()
            && let Some(handle) = s.handle
        {
            let (dx, dy) = (dx as f32 / scale, dy as f32 / scale);
            let (b, keep) = (s.bounds(), s.keeps_aspect());
            s.matrix = match handle {
                Handle::Rotate => match self.on_page(s.page, x, y) {
                    Some(p) => turn_matrix(b, p, (p.0 + dx, p.1 + dy), snap),
                    None => s.matrix,
                },
                Handle::Move => {
                    let (dx, dy) = if snap { lock_axis(dx, dy) } else { (dx, dy) };
                    let (onto, (ox, oy)) = self.carried(s.page, (x, y), dy);
                    s.onto = onto;
                    let size = self.page_size(onto).unwrap_or((f32::MAX, f32::MAX));
                    let off = [1.0, 0.0, 0.0, 1.0, ox, oy];
                    // Carried, it starts off that page's paper, and lands wholly on it.
                    let clamp = if onto == s.page {
                        clamp_move
                    } else {
                        clamp_onto
                    };
                    let m = clamp(b.under(off), drag_matrix(handle, b, dx, dy, keep), size);
                    [m[0], m[1], m[2], m[3], m[4] + ox, m[5] + oy]
                }
                _ => drag_matrix(handle, b, dx, dy, keep),
            };
        }
        self.queue_draw();
    }

    /// The page a move of a selection of `page`, pressed at `(x, y)` of the view and dragged `dy`
    /// of `page`'s points down, carries it onto: the page that point of it is over now, in the gap
    /// below a page still that page, as a text selection's drag takes one. And how far that page's
    /// points are from `page`'s, the same scale holding every page.
    fn carried(&self, page: usize, (x, y): (f64, f64), dy: f32) -> (usize, (f32, f32)) {
        let (_, cy) = self.content_at(x, y);
        let layout = self.imp().layout.borrow();
        let onto = page_at(&layout, f64::from(cy + dy * layout.scale));
        match (layout.pages.get(page), layout.pages.get(onto)) {
            (Some(from), Some(to)) if onto != page => (
                onto,
                (
                    (from.x - to.x) / layout.scale,
                    (from.y - to.y) / layout.scale,
                ),
            ),
            _ => (page, (0.0, 0.0)),
        }
    }

    /// A point of the view in page `page`'s own points, wherever it is.
    fn on_page(&self, page: usize, x: f64, y: f64) -> Option<(f32, f32)> {
        let (cx, cy) = self.content_at(x, y);
        self.imp().layout.borrow().to_page(page, cx, cy)
    }

    /// The hand let go, the drag having `moved` past a click or not and with Ctrl held to `copy`
    /// or not. A lasso holds what it took, at least half of each stroke inside it and a text by
    /// its box, or with Ctrl adds that to what is held; a click on the paper lets go of
    /// everything, and a Ctrl+click on what is held of that alone. A drag of what is held goes
    /// to the tab, and its items keep painting where they will be until the page's fresh list
    /// confirms it; a move with Ctrl leaves them where they were and drops their copies there.
    /// A move let go over another page carries them, or with Ctrl their copies, onto it.
    fn select_release(&self, moved: bool, copy: bool) {
        let let_go = self.imp().let_go.take();
        if let Some(lasso) = self.imp().lasso.take() {
            // A click's lasso, a point or a shaky few, encloses nothing, and takes what it was on.
            let taken = match lasso.click.clone().filter(|_| !moved) {
                Some(item) => vec![item],
                None => self.lassoed(&lasso),
            };
            let mut picked = self.imp().picked.borrow_mut();
            match picked
                .as_mut()
                .filter(|s| lasso.add && s.page == lasso.page)
            {
                Some(s) => {
                    for item in taken {
                        if !s.items.iter().any(|held| held.id == item.id) {
                            s.items.push(item);
                        }
                    }
                }
                None if lasso.add && taken.is_empty() => {}
                None => *picked = (!taken.is_empty()).then(|| Selection::of(lasso.page, taken)),
            }
            drop(picked);
            return self.picked_changed();
        }
        let (m, handle, carried) = {
            let mut picked = self.imp().picked.borrow_mut();
            let Some(s) = picked.as_mut() else {
                return;
            };
            let m = std::mem::replace(&mut s.matrix, accent_core::pdf::IDENTITY);
            let handle = s.handle.take();
            let onto = std::mem::replace(&mut s.onto, s.page);
            let carried = (onto != s.page).then_some(onto);
            if let Some(id) = let_go.filter(|_| !moved) {
                s.items.retain(|item| item.id != id);
                if s.items.is_empty() {
                    *picked = None;
                }
                drop(picked);
                return self.picked_changed();
            }
            (m, handle, carried)
        };
        // A click, however shaky, moves nothing, as a diagram's does.
        match (handle, carried) {
            _ if m == accent_core::pdf::IDENTITY || !moved => self.queue_draw(),
            (Some(Handle::Move), Some(onto)) => self.carry_picked(onto, m, copy),
            (Some(Handle::Move), None) if copy => {
                if let Some((page, ids)) = self.picked()
                    && let Some(f) = self.imp().on_duplicate.borrow().as_ref()
                {
                    f(page, ids, (m[4], m[5]));
                }
                self.queue_draw();
            }
            _ => self.transform_picked(m),
        }
    }

    /// What `lasso` takes of its page: each stroke at least half inside it, and each text and
    /// picture of ours whose outline is.
    fn lassoed(&self, lasso: &Lasso) -> Vec<Picked> {
        let (inks, texts) = (self.imp().inks.borrow(), self.imp().texts.borrow());
        let pictures = self.imp().pictures.borrow();
        let inks = inks.get(&lasso.page).map(Vec::as_slice).unwrap_or_default();
        let texts = texts
            .get(&lasso.page)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pictures = (pictures.get(&lasso.page))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let strokes = (inks.iter())
            .filter(|(_, ink)| accent_core::pdf::lassoed(&ink.points, &lasso.points))
            .map(Picked::stroke);
        let texts = (texts.iter())
            .filter(|(_, text)| accent_core::pdf::lassoed(&outline(text.bounds), &lasso.points))
            .map(Picked::text);
        let pictures = (pictures.iter().map(Picked::picture))
            .filter(|picture| accent_core::pdf::lassoed(&picture.points, &lasso.points));
        strokes.chain(texts).chain(pictures).collect()
    }

    /// Under the Select tool the pointer says what a press would do: a handle's own cursor, the
    /// move cursor over what is held and inside its box, the arrow elsewhere, a stroke or a text
    /// not held included. Set only when that changes.
    fn hover(&self, x: f64, y: f64) {
        let imp = self.imp();
        if imp.mode.get() != Mode::Select || imp.dot.get() || imp.drag_from.get().is_some() {
            return;
        }
        // Whether what is under the pointer is held, as `select_press` asks.
        let held = || {
            let (page, at) = self.nearest_page_point(x, y)?;
            let item = self.pick_at(page, at)?;
            let picked = imp.picked.borrow();
            let s = picked.as_ref().filter(|s| s.page == page);
            Some(s.is_some_and(|s| s.items.iter().any(|i| i.id == item.id)))
        };
        let name = match (self.handle_under(x, y), held()) {
            (Some(handle), _) if handle != Handle::Move => handle.cursor(),
            (_, Some(true)) | (Some(_), None) => "move",
            _ => "default",
        };
        if self.cursor().and_then(|c| c.name()).as_deref() != Some(name) {
            self.set_cursor_from_name(Some(name));
        }
    }

    /// Tell the tab which strokes the eraser passed over since it was last reported, and what a
    /// partial eraser leaves of each.
    fn erase_at(&self, x: f64, y: f64) {
        let Some((page, _)) = self.nearest_page_point(x, y) else {
            return;
        };
        let at = self.point_on(page, x, y);
        // The line from where the drag was last reported on this page, not the point alone: a
        // drag reports once a frame, and a quick pass lands its reports either side of a stroke.
        let from = match self.imp().erasing.replace(Some((page, at))) {
            Some((was, from)) if was == page => from,
            _ => at,
        };
        let (radius, partial) = {
            let style = self.imp().style.borrow();
            (
                width_of(Mode::Eraser, style.eraser_radius),
                style.eraser_partial,
            )
        };
        // Hit-tested here, against the strokes the tab keeps for this page, rather than on the
        // render thread: that read and flattened every annotation on the page under the pdfium
        // lock, once per pointer event of the drag. Taken out of the list at once, so a drag
        // that passes over one again does not ask for it twice; what a partial eraser leaves goes
        // in at once, named here, so the next report can cut it again before the thread answers.
        let mut taken = Vec::new();
        if let Some(list) = self.imp().inks.borrow_mut().get_mut(&page) {
            for (id, ink) in std::mem::take(list) {
                // To the stroke's edge rather than its middle: a highlighter is 10.5 pt across.
                let reach = radius + ink.style.width / 2.0;
                if !accent_core::pdf::swept(&ink.points, from, at, reach) {
                    list.push((id, ink));
                    continue;
                }
                if !partial {
                    taken.push((id, None));
                    continue;
                }
                // Another editor's stroke that a cut would redraw wrongly is left alone.
                let runs = ink
                    .cuttable
                    .then(|| accent_core::pdf::cut(&ink.points, from, at, reach));
                let Some(Some(runs)) = runs else {
                    list.push((id, ink));
                    continue;
                };
                let mut pieces = Vec::with_capacity(runs.len());
                for points in runs {
                    let name = fresh_id();
                    pieces.push(name);
                    list.push((name, piece_of(&ink, points)));
                }
                taken.push((
                    id,
                    Some(Pass {
                        from,
                        to: at,
                        radius,
                        pieces,
                    }),
                ));
            }
        }
        // A text of ours goes whole, under either eraser, once the pass comes within reach of
        // its box.
        if let Some(list) = self.imp().texts.borrow_mut().get_mut(&page) {
            list.retain(|(id, text)| {
                let b = text.bounds;
                let hit = b.contains(at) || accent_core::pdf::swept(&outline(b), from, at, radius);
                if hit {
                    taken.push((*id, None));
                }
                !hit
            });
        }
        if let Some(f) = self.imp().on_erase.borrow().as_ref() {
            for (id, pass) in taken {
                self.relisted(page);
                f(page, id, pass, self.imp().erased.replace(true));
            }
        }
    }

    /// A point on a page in that page's own points, clamped into the paper.
    ///
    /// The clamp is the page edge: a stroke pulled off the paper stops at it rather than being
    /// drawn where no viewer would show it.
    fn point_on(&self, page: usize, x: f64, y: f64) -> (f32, f32) {
        let (cx, cy) = self.content_at(x, y);
        let layout = self.imp().layout.borrow();
        let at = layout.to_page(page, cx, cy);
        let Some(((x, y), (pw, ph))) = at.zip(self.page_size(page)) else {
            return (0.0, 0.0);
        };
        (x.clamp(0.0, pw), y.clamp(0.0, ph))
    }

    /// Report the two ends of a drag, each as a page and a point on it, and what each takes in.
    fn select_between(&self, x0: f64, y0: f64, x1: f64, y1: f64) {
        let (Some(from), Some(to)) = (
            self.nearest_page_point(x0, y0),
            self.nearest_page_point(x1, y1),
        ) else {
            return;
        };
        let unit = self.imp().unit.get();
        let handler = self.imp().on_select.borrow();
        if let Some(f) = handler.as_ref() {
            f(self, Span { from, to, unit });
        }
    }

    /// A selection's drag from `from` reached `to`: the text between them is selected, and under
    /// a finger or a pen, which cover what they select, the loupe shows it above the hand and the
    /// handles come up at its ends.
    fn drag_select(&self, from: (f64, f64), to: (f64, f64), hand: Hand) {
        self.select_between(from.0, from.1, to.0, to.1);
        self.show_handles(hand != Hand::Mouse);
        if hand != Hand::Mouse {
            self.loupe(Some(to));
        }
    }

    /// A selection's drag by `hand`, as the gesture makes one once it is a selection. Only
    /// `ACCENT_BENCH_PDF=loupe` drives it, no finger reaching a headless window.
    #[cfg(feature = "bench")]
    pub fn bench_drag_select(&self, from: (f64, f64), to: (f64, f64), hand: Hand) {
        self.drag_select(from, to, hand);
    }

    /// The hand let go of a selection's drag. Only `ACCENT_BENCH_PDF=loupe` asks.
    #[cfg(feature = "bench")]
    pub fn bench_lift(&self) {
        self.loupe(None);
    }

    /// Map off-paper points to page coordinates for selection drags through margins and gaps.
    /// Coordinates may be negative or exceed page height; nearest-glyph lookup anchors them
    /// without clamping.
    pub(crate) fn nearest_page_point(&self, x: f64, y: f64) -> Option<(usize, (f32, f32))> {
        let (cx, cy) = self.content_at(x, y);
        let layout = self.imp().layout.borrow();
        let page = page_at(&layout, f64::from(cy));
        Some((page, layout.to_page(page, cx, cy)?))
    }
}

/// How near the view's edge a drag scrolls it, in pixels: a diagram canvas's, draw.io's
/// `scrollPointToVisible` border.
const EDGE: f64 = 20.0;

/// The edge of a box, round from its top-left corner, as a polyline: how a lasso measures a
/// text, and the eraser too.
fn outline(b: accent_core::pdf::Rect) -> [(f32, f32); 5] {
    let (l, t, r, bt) = (b.left, b.top, b.right, b.bottom);
    [(l, t), (r, t), (r, bt), (l, bt), (l, t)]
}

/// The positions GDK merged into the motion `gesture` is handling, oldest first, in `view`'s
/// coordinates. A frame's motions reach a gesture as the last of them, the earlier ones its
/// history, in surface coordinates; a pen's too, which is all `GestureStylus::backlog` maps.
fn merged(gesture: &gtk::GestureDrag, view: &PdfView) -> Vec<(f64, f64)> {
    let event = gesture.current_event();
    let event = event.filter(|e| e.event_type() == gdk::EventType::MotionNotify);
    let (Some(event), Some(native)) = (event, view.native()) else {
        return Vec::new();
    };
    let (sx, sy) = native.surface_transform();
    let (x, y) = (gdk::AxisUse::X.into_glib(), gdk::AxisUse::Y.into_glib());
    event
        .history()
        .iter()
        .filter_map(|c| {
            let (hx, hy) = (c.axes()[x as usize] - sx, c.axes()[y as usize] - sy);
            let at = graphene::Point::new(hx as f32, hy as f32);
            let at = native.compute_point(view, &at)?;
            Some((f64::from(at.x()), f64::from(at.y())))
        })
        .collect()
}

/// Whether the seat has a stylus at all. Asked on the press rather than cached: a tablet can be
/// plugged in mid-session.
fn stylus_attached() -> bool {
    #[cfg(feature = "bench")]
    if BENCH_STYLUS.get() {
        return true;
    }
    gdk::Display::default()
        .and_then(|d| d.default_seat())
        .is_some_and(|s| !s.devices(gdk::SeatCapabilities::TABLET_STYLUS).is_empty())
}

#[cfg(feature = "bench")]
thread_local! {
    /// Whether a drill has put a stylus on the seat (`PdfView::bench_stylus`).
    static BENCH_STYLUS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A piece a partial eraser leaves of `ink`: its style along `points`, as the render thread will
/// draw it. The object is the parent's until the render thread draws it; names are what the
/// tools go by.
fn piece_of(
    ink: &accent_core::pdf::InkShape,
    points: Vec<(f32, f32)>,
) -> accent_core::pdf::InkShape {
    let bounds = points
        .iter()
        .map(|&p| accent_core::pdf::Rect::from_corners(p, p))
        .reduce(accent_core::pdf::Rect::union)
        .unwrap_or(ink.bounds)
        .grow(ink.style.width / 2.0 + 1.0);
    accent_core::pdf::InkShape {
        at: ink.at,
        points,
        bounds,
        style: ink.style,
        cuttable: true,
        ours: true,
    }
}

/// What pressed: a stylus by its tool, since Wayland exposes a tablet as a logical mouse, or by
/// its device's source on X11 without libwacom; a finger by its touchscreen.
fn hand_of(controller: &impl IsA<gtk::EventController>) -> Hand {
    let tool = controller.current_event().and_then(|e| e.device_tool());
    let source = controller.current_event_device().map(|d| d.source());
    match (tool, source) {
        (Some(tool), _) => Hand::Pen {
            eraser: tool.tool_type() == gdk::DeviceToolType::Eraser,
        },
        (None, Some(gdk::InputSource::Pen)) => Hand::Pen { eraser: false },
        (None, Some(gdk::InputSource::Touchscreen)) => Hand::Finger,
        _ => Hand::Mouse,
    }
}

/// The stylus's pointer: a dark dot ringed in white so it reads on any paper, its hotspot in the
/// middle. Drawn here because no cursor theme names a dot, and built once per thread.
fn dot_cursor() -> gdk::Cursor {
    const SIZE: i32 = 7;
    thread_local! {
        static DOT: gdk::Cursor = {
            let middle = (SIZE / 2) as f32;
            let pixels: Vec<u8> = (0..SIZE * SIZE)
                .flat_map(|at| {
                    let d = ((at % SIZE) as f32 - middle).hypot((at / SIZE) as f32 - middle);
                    // How much of the pixel the ring and the dot inside it cover: a soft pixel
                    // at each edge rather than a jagged one.
                    let (ring, dot) = ((3.5 - d).clamp(0.0, 1.0), (2.5 - d).clamp(0.0, 1.0));
                    let grey = (255.0 * (1.0 - dot)) as u8;
                    [grey, grey, grey, (255.0 * ring) as u8]
                })
                .collect();
            let texture = gdk::MemoryTexture::new(
                SIZE,
                SIZE,
                gdk::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_owned(pixels),
                SIZE as usize * 4,
            );
            gdk::Cursor::from_texture(&texture, SIZE / 2, SIZE / 2, None)
        };
    }
    DOT.with(Clone::clone)
}
