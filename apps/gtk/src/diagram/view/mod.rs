//! Scrollable display-list canvas with selection, handles and drag feedback.
//!
//! Gestures emit [`Edit`]s; the tab updates the model and supplies a new [`Sheet`].
//! Keeping edits outside the widget makes each gesture one undo step. Scrolling uses
//! [`crate::scrollable`].

mod drag;
mod overlay;
mod preview;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use accent_drawio::{CellId, Color, Point, Rect};
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

use super::geometry::{self, End, Frame, GAP, HANDLE, Sheet, TOLERANCE, Zoom};
use super::paint::{self, Cache, Tint};
use super::sharp::Renders;
use super::tools::Tool;
use crate::{scrollable, theme};
use drag::{Drag, Mods};
use preview::Preview;

/// What a gesture on the canvas asks of the diagram.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Replace the selection.
    Select(Vec<CellId>),
    Move {
        ids: Vec<CellId>,
        delta: Point,
    },
    /// Copies of `ids` dropped `delta` away, as draw.io's Ctrl+drag drops them
    /// (`mxGraph.moveCells` with `clone`): copied as Copy copies them and pasted there.
    Copy {
        ids: Vec<CellId>,
        delta: Point,
    },
    /// Shape `id` to `rect`, with `alone` (Alt) what it holds kept as it is rather than scaled.
    Resize {
        id: CellId,
        rect: Rect,
        alone: bool,
    },
    /// A new shape or text box at `rect`.
    Add {
        tool: Tool,
        rect: Rect,
    },
    /// A new shape or text box of its tool's size around `at`: a click with the tool.
    Drop {
        tool: Tool,
        at: Point,
    },
    /// A new edge; an end with no cell dangles at its point, and one pinned to a connection
    /// point carries its constraint.
    Connect {
        source: End,
        target: End,
    },
    /// Edit this cell's label.
    Label(CellId),
    /// Turn a shape to `degrees`.
    Rotate {
        id: CellId,
        degrees: f64,
    },
    /// Turn line `id`'s ends and waypoints `degrees` about `centre`, in page units: a line has
    /// no turn of its own.
    Turn {
        id: CellId,
        centre: Point,
        degrees: f64,
    },
    /// Put the source end (else the target end) of edge `id` on `end`.
    End {
        id: CellId,
        source: bool,
        end: End,
    },
    /// Put the label of edge `id` at `at`, in page units.
    LabelAt {
        id: CellId,
        at: Point,
    },
    /// Give edge `id` these waypoints, in page units.
    Points {
        id: CellId,
        points: Vec<Point>,
    },
    /// Turn edge `id`'s elbow the other way (draw.io's `Graph.flipEdge`).
    FlipElbow(CellId),
    /// Go where a shape's link leads (draw.io's `link`).
    Follow(String),
}

/// The layer and the style the tab gives the cell an [`Edit::Add`] or an [`Edit::Connect`] makes
/// ([`DiagramView::connect_new_cell`]).
#[derive(Debug, Clone)]
pub struct NewCell {
    pub layer: CellId,
    pub style: String,
}

type MakeCell = Box<dyn Fn(&Edit) -> Option<NewCell>>;

/// A change marked on the page shown, in its page units, in the hue of what happened: a shape
/// framed as it is turned, or an arrow traced along its route ([`DiagramView::set_marks`]).
#[derive(Debug, Clone)]
pub struct Mark {
    /// A shape's frame, or the box an arrow's route is drawn in.
    pub rect: Rect,
    /// How far the shape is turned, in degrees.
    pub rotation: f64,
    /// An arrow's route, traced rather than framed.
    pub route: Option<Vec<Point>>,
    pub kind: accent_drawio::diff::Kind,
    /// The change Next or Previous Change is at, drawn wider.
    pub current: bool,
}

glib::wrapper! {
    pub struct DiagramView(ObjectSubclass<imp::DiagramView>)
        @extends gtk::Widget,
        @implements gtk::Scrollable, gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for DiagramView {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagramView {
    pub fn new() -> DiagramView {
        let view: DiagramView = glib::Object::new();
        // Bubble phase, ahead of the scrolled window's own controller, as the PDF view does.
        crate::zoom::zoom_on_wheel(
            &view,
            gtk::PropagationPhase::Bubble,
            glib::clone!(
                #[weak]
                view,
                move |out| view.zoom_step(out, view.imp().over.get())
            ),
        );
        view
    }

    /// Put a page on the canvas: a new display list after an edit, a page switch or a reload.
    /// What is on screen stays where it is, even when the drawing grew past the edge it had.
    pub fn show(&self, sheet: impl Into<Rc<Sheet>>) {
        let imp = self.imp();
        let before = imp.frame.get();
        imp.cache.forget();
        // A preview is of the page before; a drag still under way starts one of this page.
        imp.preview.take();
        *imp.sheet.borrow_mut() = Some(sheet.into());
        self.relayout();
        let after = imp.frame.get();
        if imp.laid_out.get() && before.scale == after.scale {
            let (x, y) = self.scroll();
            self.set_scroll((x + after.x - before.x, y + after.y - before.y));
        }
        self.queue_draw();
    }

    pub fn sheet(&self) -> Option<Rc<Sheet>> {
        self.imp().sheet.borrow().clone()
    }

    /// Change canvas tint, rebuilding coloured label layouts and drag previews.
    /// Keep the model, formula snapshots and pictures unchanged.
    pub fn set_tint(&self, tint: Tint) {
        let imp = self.imp();
        if imp.tint.replace(tint) != tint {
            imp.cache.forget();
            imp.preview.take();
            self.queue_draw();
        }
    }

    /// Draw the pictures the page links from the web, as downloaded, or as their boxes.
    pub fn set_web(&self, on: bool) {
        let imp = self.imp();
        imp.cache.set_web(on);
        imp.cache.forget();
        imp.preview.take();
        self.queue_draw();
    }

    /// Read the pictures the page names by a path through `files`, or draw them as their boxes.
    pub fn set_files(&self, files: Option<super::files::Files>) {
        let imp = self.imp();
        imp.cache.set_files(files);
        imp.cache.forget();
        imp.preview.take();
        self.queue_draw();
    }

    /// Read again the pictures `files` names by `srcs`, whose files changed, came or went, each
    /// drawn as it was until it lands (`Cache::reread`).
    pub fn reread(&self, files: &super::files::Files, srcs: &[String]) {
        self.imp().cache.reread(files, srcs);
        self.queue_draw();
    }

    /// Mark these changes over the page, under the selection. They are in the units of the page
    /// shown, so a page shown in its place, such as the other revision, wants its own.
    pub fn set_marks(&self, marks: Vec<Mark>) {
        *self.imp().marks.borrow_mut() = marks;
        self.queue_draw();
    }

    /// Paint the labels of these cells as the find bar's hits, over the page and under the
    /// selection.
    pub fn set_found(&self, cells: Vec<CellId>) {
        if *self.imp().found.borrow() != cells {
            *self.imp().found.borrow_mut() = cells;
            self.queue_draw();
        }
    }

    /// Where the label of cell `id` was last painted, in the canvas's own coordinates. Only
    /// `ACCENT_BENCH_DIAGRAM_NAV` asks.
    #[cfg(feature = "bench")]
    pub fn label_rect(&self, id: &str) -> Option<graphene::Rect> {
        let sheet = self.sheet()?;
        let index = sheet.scene.prims.iter().position(|p| p.is_label_of(id))?;
        let block = self.imp().cache.label_box(index)?;
        let (sx, sy) = self.shown_scroll();
        let r = paint::grect(&self.imp().frame.get().rect(&block));
        Some(r.offset_r(-sx as f32, -sy as f32))
    }

    pub fn set_selection(&self, ids: &[CellId]) {
        *self.imp().selection.borrow_mut() = ids.to_vec();
        self.queue_draw();
    }

    pub fn selection(&self) -> Vec<CellId> {
        self.imp().selection.borrow().clone()
    }

    pub fn set_tool(&self, tool: Tool) {
        self.imp().tool.set(tool);
        self.set_cursor_from_name(None);
    }

    /// Space held: a drag moves the page rather than what is on it.
    pub fn set_panning(&self, on: bool) {
        self.imp().panning.set(on);
        self.set_cursor_from_name(on.then_some("grab"));
    }

    /// A page to read, not to edit, as a presented one is: a drag moves the page, and no click
    /// selects, moves, draws or opens a label.
    pub fn set_read_only(&self, on: bool) {
        self.imp().read_only.set(on);
        self.set_cursor_from_name(None);
    }

    /// Show the page's grid at all times, not only while something is placed (Show Grid).
    pub fn set_show_grid(&self, on: bool) {
        self.imp().show_grid.set(on);
        self.queue_draw();
    }

    /// Leave the label of `cell` to the editor open over it, undrawn until `None`, so a label
    /// larger than the editor does not show round it.
    pub fn set_editing(&self, cell: Option<CellId>) {
        self.imp().editing.replace(cell);
        self.queue_draw();
    }

    pub fn zoom(&self) -> Zoom {
        self.imp().zoom.get()
    }

    /// The scale on screen, whatever the zoom mode.
    pub fn scale(&self) -> f64 {
        self.imp().frame.get().scale
    }

    /// Fit the page, its width or its height, or zoom to a scale keeping the middle of the view
    /// where it is. Fitting also brings the page to the middle, which is what a reset is for.
    pub fn set_zoom(&self, zoom: Zoom) {
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        match zoom {
            Zoom::Scale(_) => self.zoom_around(zoom, Some((w / 2.0, h / 2.0))),
            _ => {
                crate::widgets::stop_coasting(self);
                self.imp().zoom.set(zoom);
                self.relayout();
                self.centre_page();
                self.zoomed();
            }
        }
    }

    /// One zoom step in or out, keeping what is under `at` (widget coordinates) in place.
    pub fn zoom_step(&self, out: bool, at: Option<(f64, f64)>) {
        let from = self.scale();
        let to = crate::zoom::clamp_scale(crate::zoom::stepped_zoom(from, out));
        self.zoom_around(Zoom::Scale(to), at);
    }

    /// Zoom to `zoom`, the multiple of the page's size a pinch has reached, keeping what is under
    /// `at`, between the fingers, where it is.
    pub fn pinched(&self, zoom: f64, at: (f64, f64)) {
        let zoom = Zoom::Scale(crate::zoom::clamp_scale(zoom));
        if self.zoom() != zoom {
            self.zoom_around(zoom, Some(at));
        }
    }

    fn zoom_around(&self, zoom: Zoom, at: Option<(f64, f64)>) {
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        let (x, y) = at.unwrap_or((w / 2.0, h / 2.0));
        crate::widgets::stop_coasting(self);
        let under = self.page_at(x, y);
        self.imp().zoom.set(zoom);
        self.relayout();
        let c = self.imp().frame.get().to_content(under);
        self.set_scroll((c.x - x, c.y - y));
        self.zoomed();
    }

    /// The readout for the status bar: `Fit` or a percentage.
    pub fn zoom_label(&self) -> String {
        match self.zoom() {
            Zoom::Fit => "Fit".to_string(),
            Zoom::Width => "Fit Width".to_string(),
            Zoom::Height => "Fit Height".to_string(),
            Zoom::Scale(s) => format!("{:.0} %", s * 100.0),
        }
    }

    /// How far the content is scrolled, in whole pixels, which keep a one-pixel line on them.
    pub fn scroll(&self) -> (f64, f64) {
        let (x, y) = self.imp().scroll.scroll();
        (x.round(), y.round())
    }

    pub fn set_scroll(&self, at: (f64, f64)) {
        self.imp().scroll.set_scroll(at);
    }

    /// Whether drawing remains below (`down`) or above the viewport, excluding [`GAP`].
    /// Ignoring the margin prevents a stroke just beyond a fitted page from consuming
    /// an extra scroll notch.
    pub fn has_room(&self, down: bool) -> bool {
        let Some(v) = self.imp().scroll.v() else {
            return false;
        };
        match down {
            true => v.value() + v.page_size() < v.upper() - GAP,
            false => v.value() > v.lower() + GAP,
        }
    }

    /// Scroll to the top of the drawing, or to its bottom, at the zoom it is at.
    pub fn land(&self, top: bool) {
        if let Some(v) = self.imp().scroll.v() {
            v.set_value(match top {
                true => v.lower(),
                false => v.upper() - v.page_size(),
            });
        }
    }

    /// Where the diagram is left: the zoom and scroll to come back to. Applied once the widget
    /// has a size, which is when a scroll position means anything.
    pub fn restore(&self, zoom: Zoom, scroll: (f64, f64)) {
        self.imp().zoom.set(zoom);
        self.imp().pending_scroll.set(Some(scroll));
        self.relayout();
    }

    /// The cell a secondary click at widget `(x, y)` is about: the selected one under it, else
    /// the one a click there would select (`Sheet::pick`); `None` over empty page.
    pub fn cell_at(&self, x: f64, y: f64) -> Option<CellId> {
        let sheet = self.sheet()?;
        let tolerance = TOLERANCE / self.scale();
        let pick = sheet.pick(self.page_at(x, y), tolerance, &self.selection())?;
        Some(pick.held.unwrap_or(pick.cell))
    }

    /// Where draw.io puts what is pasted without a place of its own (`Graph.getInsertPoint`): a
    /// grid step in from the top-left of what is on screen, on the grid, never off the page's
    /// top or left.
    pub fn insert_point(&self, grid: f64) -> Point {
        let at = self.page_at(0.0, 0.0);
        let snap = |v: f64| (v.max(0.0) / grid + 1.0).round() * grid;
        Point::new(snap(at.x), snap(at.y))
    }

    /// A page rectangle in widget coordinates.
    pub fn to_widget(&self, r: &Rect) -> Rect {
        let c = self.imp().frame.get().rect(r);
        let (sx, sy) = self.scroll();
        c.translate(-sx, -sy)
    }

    /// Scroll just enough to have `r` (page units) on screen.
    pub fn reveal(&self, r: &Rect) {
        let c = self.imp().frame.get().rect(r);
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        let (mut x, mut y) = self.scroll();
        x = x.min(c.x - HANDLE).max(c.right() + HANDLE - w);
        y = y.min(c.y - HANDLE).max(c.bottom() + HANDLE - h);
        self.set_scroll((x, y));
    }

    /// The shape with a link under widget `(x, y)`, and the link (`Sheet::link_at`).
    pub fn link_at(&self, x: f64, y: f64) -> Option<(CellId, String)> {
        let tolerance = TOLERANCE / self.scale();
        self.sheet()?.link_at(self.page_at(x, y), tolerance)
    }

    /// Bring `r` (page units) to the middle of the view, unless it is on screen whole already.
    pub fn centre(&self, r: &Rect) {
        let c = self.imp().frame.get().rect(r);
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        let (x, y) = self.scroll();
        if c.x >= x && c.y >= y && c.right() <= x + w && c.bottom() <= y + h {
            return;
        }
        self.set_scroll((c.x + c.w / 2.0 - w / 2.0, c.y + c.h / 2.0 - h / 2.0));
    }

    /// A cache sharing the canvas's pictures, for the Outline's thumbnails.
    pub fn pictures(&self) -> Cache {
        self.imp().cache.sharing()
    }

    /// The copies of the SVG pictures drawn on the page, for a drill.
    #[cfg(feature = "bench")]
    pub fn svg_copies(&self) -> Vec<super::sharp::Want> {
        self.imp().cache.svg_copies()
    }

    /// How many pictures of the page are drawn, for a drill.
    #[cfg(feature = "bench")]
    pub fn pictures_drawn(&self) -> usize {
        self.imp().cache.pictures_drawn()
    }

    /// Whether the page has been laid out at the canvas's size: a drill aiming at it waits.
    #[cfg(feature = "bench")]
    pub fn laid_out(&self) -> bool {
        self.imp().laid_out.get()
    }

    pub fn connect_edit(&self, f: impl Fn(Edit) + 'static) {
        *self.imp().on_edit.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_zoom(&self, f: impl Fn() + 'static) {
        *self.imp().on_zoom.borrow_mut() = Some(Box::new(f));
    }

    /// Ask `f` what the cell a drawing drag adds is made of, so the drag shows it as its release
    /// will leave it.
    pub fn connect_new_cell(&self, f: impl Fn(&Edit) -> Option<NewCell> + 'static) {
        *self.imp().new_cell.borrow_mut() = Some(Box::new(f));
    }

    /// Tell `f`, each frame the page is drawn, what the drag under way would do on its release,
    /// or `None` while there is none.
    pub fn connect_drag_preview(&self, f: impl Fn(Option<&Edit>) + 'static) {
        *self.imp().on_drag.borrow_mut() = Some(Box::new(f));
    }

    /// Show `edit` on the page as a drag's live preview is shown, until it is made or `None`
    /// takes it away: a change a Properties row holds until it lands.
    pub fn show_held(&self, edit: Option<Edit>) {
        if *self.imp().held.borrow() != edit {
            self.imp().held.replace(edit);
            self.queue_draw();
        }
    }

    /// What [`DiagramView::show_held`] shows, for a drill.
    #[cfg(feature = "bench")]
    pub fn held(&self) -> Option<Edit> {
        self.imp().held.borrow().clone()
    }

    fn emit(&self, edit: Edit) {
        if let Some(f) = self.imp().on_edit.borrow().as_ref() {
            f(edit);
        }
    }

    fn zoomed(&self) {
        self.imp().cache.forget();
        self.queue_draw();
        if let Some(f) = self.imp().on_zoom.borrow().as_ref() {
            f();
        }
    }

    /// The page point under a widget coordinate.
    pub(super) fn page_at(&self, x: f64, y: f64) -> Point {
        let (sx, sy) = self.shown_scroll();
        self.imp().frame.get().to_page(Point::new(x + sx, y + sy))
    }

    /// Where the content is drawn from: the scroll, and the pull of a push past the page's edge.
    fn shown_scroll(&self) -> (f64, f64) {
        let (x, y) = self.scroll();
        (x, y + self.imp().pull.get().round())
    }

    /// Pull the page `px` off its edge at once, down positive, stopping a spring back under way.
    pub fn set_pull(&self, px: f64) {
        let imp = self.imp();
        if let Some(spring) = imp.spring.take() {
            spring.pause();
        }
        if imp.pull.replace(px) != px {
            self.queue_draw();
        }
    }

    /// Let the pull go: the page springs back over [`crate::widgets::FADE_MS`], easing out, and at
    /// once with animations off.
    pub fn release_pull(&self) {
        let from = self.imp().pull.get();
        if from == 0.0 {
            return;
        }
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |px| {
                view.imp().pull.set(px);
                view.queue_draw();
            }
        ));
        let spring = adw::TimedAnimation::new(self, from, 0.0, crate::widgets::FADE_MS, target);
        spring.set_easing(adw::Easing::EaseOutCubic);
        spring.connect_done(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| drop(view.imp().spring.take())
        ));
        if let Some(old) = self.imp().spring.replace(Some(spring.clone())) {
            old.pause();
        }
        spring.play();
    }

    /// How far the page is pulled off its edge now, for a drill.
    #[cfg(feature = "bench")]
    pub fn pull(&self) -> f64 {
        self.imp().pull.get()
    }

    /// Scroll a frame at a time while a drag rests near the canvas's edge or past it, as the
    /// Outline's strip does (`scrollable::edge_speed`), and grow the canvas right or down to
    /// scroll on into past the drawing, as draw.io's `scrollPointToVisible` does with
    /// `autoExtend`, so what is dragged can be dropped beyond what the canvas had.
    fn edge_scroll(&self) {
        if self.imp().ticking.replace(true) {
            return;
        }
        self.add_tick_callback(|view, _| {
            let imp = view.imp();
            let (x, y) = imp.at.get();
            let (w, h) = (f64::from(view.width()), f64::from(view.height()));
            let by = (edge_speed(x, w), edge_speed(y, h));
            let dragging = !matches!(*imp.drag.borrow(), None | Some(Drag::Pan { .. }));
            if !dragging || by == (0.0, 0.0) {
                imp.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            let (sx, sy) = imp.scroll.scroll();
            // How far past the end of each scrollbar the scroll would go.
            let short = |a: Option<gtk::Adjustment>, to: f64| {
                a.map_or(0.0, |a| (to - (a.upper() - a.page_size())).max(0.0))
            };
            let (h, v) = (imp.scroll.h(), imp.scroll.v());
            let grow = (short(h, sx + by.0), short(v, sy + by.1));
            if grow != (0.0, 0.0) {
                let (gx, gy) = imp.grown.get();
                imp.grown.set((gx + grow.0, gy + grow.1));
                view.relayout();
            }
            view.set_scroll((sx + by.0, sy + by.1));
            // At the top or left end, where the canvas does not grow, there is nothing to do.
            if imp.scroll.scroll() == (sx, sy) {
                imp.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            // The pointer stayed put and the page moved under it.
            imp.pointer.set(view.page_at(x, y));
            view.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    /// Let go of the room a drag grew that the view no longer shows, once no drag needs it: what
    /// is on screen stays, so a drop never moves the page, and the rest goes as it scrolls back.
    fn melt(&self) {
        let imp = self.imp();
        let (gx, gy) = imp.grown.get();
        if (gx, gy) == (0.0, 0.0) || imp.drag.borrow().is_some() {
            return;
        }
        // What the view shows past the end the canvas has without the room.
        let shown = |a: Option<gtk::Adjustment>, grown: f64| {
            a.map_or(0.0, |a| a.value() + a.page_size() - (a.upper() - grown))
                .clamp(0.0, grown)
        };
        let kept = (shown(imp.scroll.h(), gx), shown(imp.scroll.v(), gy));
        if kept != (gx, gy) {
            imp.grown.set(kept);
            self.relayout();
        }
    }

    fn centre_page(&self) {
        let Some(sheet) = self.sheet() else { return };
        let c = self.imp().frame.get().to_content(sheet.shown().centre());
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        self.set_scroll((c.x - w / 2.0, c.y - h / 2.0));
    }

    /// Work out the frame for the current size and zoom, and tell the scrollbars.
    fn relayout(&self) {
        let imp = self.imp();
        let (w, h) = (f64::from(self.width()), f64::from(self.height()));
        let Some(sheet) = self.sheet() else { return };
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let shown = sheet.shown();
        let scale = geometry::zoom_scale(imp.zoom.get(), (shown.w, shown.h), (w, h));
        let (frame, size) = geometry::frame(sheet.extent, scale, (w, h));
        if imp.frame.replace(frame).scale != frame.scale {
            imp.cache.forget();
        }
        // With the room a drag grew right and down (`edge_scroll`), which moves nothing drawn.
        let (gx, gy) = imp.grown.get();
        imp.scroll.configure((size.0 + gx, size.1 + gy), (w, h));
        if !imp.laid_out.replace(true) && imp.pending_scroll.get().is_none() {
            self.centre_page();
        }
        if let Some(scroll) = imp.pending_scroll.take() {
            self.set_scroll(scroll);
        }
        self.queue_draw();
    }
}

/// How near the canvas's edge a drag scrolls it, in pixels: draw.io's `scrollPointToVisible`
/// border, inside the [`GAP`] round a fitted page, so a drag to the sheet's edge stays put.
const EDGE: f64 = 20.0;

/// How fast a drag at `at` along the canvas `length` long scrolls it ([`scrollable::edge_speed`]).
fn edge_speed(at: f64, length: f64) -> f64 {
    scrollable::edge_speed(at, length, EDGE)
}

/// Where two rectangles overlap, if they do.
fn intersection(a: &Rect, b: &Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (r, bottom) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
    (r > x && bottom > y).then(|| Rect::new(x, y, r - x, bottom - y))
}

mod imp {
    use super::*;
    use crate::scrollable::Adjustments;

    type OnEdit = Box<dyn Fn(Edit)>;
    type OnZoom = Box<dyn Fn()>;
    type OnDrag = Box<dyn Fn(Option<&Edit>)>;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::DiagramView)]
    pub struct DiagramView {
        #[property(name = "hadjustment", type = Option<gtk::Adjustment>, get = |v: &Self| v.scroll.h(), set = Self::adopt_h, nullable, override_interface = gtk::Scrollable)]
        #[property(name = "vadjustment", type = Option<gtk::Adjustment>, get = |v: &Self| v.scroll.v(), set = Self::adopt_v, nullable, override_interface = gtk::Scrollable)]
        pub scroll: Adjustments,
        #[property(get, set, override_interface = gtk::Scrollable, builder(gtk::ScrollablePolicy::Minimum))]
        pub hscroll_policy: Cell<gtk::ScrollablePolicy>,
        #[property(get, set, override_interface = gtk::Scrollable, builder(gtk::ScrollablePolicy::Minimum))]
        pub vscroll_policy: Cell<gtk::ScrollablePolicy>,
        pub sheet: RefCell<Option<Rc<Sheet>>>,
        pub selection: RefCell<Vec<CellId>>,
        pub marks: RefCell<Vec<Mark>>,
        /// The cells the find bar hits on the page ([`DiagramView::set_found`]).
        pub found: RefCell<Vec<CellId>>,
        pub zoom: Cell<Zoom>,
        pub frame: Cell<Frame>,
        /// Whether the widget has had a size yet: the first layout centres the page.
        pub laid_out: Cell<bool>,
        pub pending_scroll: Cell<Option<(f64, f64)>>,
        pub tool: Cell<Tool>,
        pub panning: Cell<bool>,
        pub read_only: Cell<bool>,
        pub show_grid: Cell<bool>,
        /// The cell whose label is being edited, which the canvas leaves to the editor.
        pub editing: RefCell<Option<CellId>>,
        pub(super) drag: RefCell<Option<Drag>>,
        pub(super) preview: RefCell<Option<Preview>>,
        /// What the drag under way asks for this frame and the guides it snapped to
        /// ([`super::DiagramView::drag_edit`]), which the overlay draws.
        pub(super) dragged: RefCell<(Option<Edit>, Vec<accent_drawio::guide::Line>)>,
        /// Whether the drag under way has gone past `slop`.
        pub moved: Cell<bool>,
        /// How far, in pixels, the press under way may travel and still be a click, more with a
        /// finger or a pen ([`crate::widgets::click_slop`]).
        slop: Cell<f64>,
        /// Where the pointer is in the drag under way, in page units.
        pub pointer: Cell<Point>,
        /// The keys held in the drag under way.
        pub(super) mods: Cell<Mods>,
        /// Where the pointer is in the drag under way, in the widget's coordinates, which a drag
        /// resting near the edge scrolls from.
        pub at: Cell<(f64, f64)>,
        /// The room right of and below the drawing that a drag near the edge grew, in pixels.
        pub grown: Cell<(f64, f64)>,
        /// Whether a drag near the edge is scrolling the canvas each frame.
        pub ticking: Cell<bool>,
        /// Where the pointer is over the canvas, until it leaves: what a Ctrl+wheel zooms around.
        pub over: Cell<Option<(f64, f64)>>,
        pub cache: Cache,
        /// The frames painted and the SVG pictures' copies they ask for (`sharp`).
        pub renders: Renders,
        /// The colours the page is painted in.
        pub tint: Cell<Tint>,
        pub on_edit: RefCell<Option<OnEdit>>,
        pub on_zoom: RefCell<Option<OnZoom>>,
        pub new_cell: RefCell<Option<MakeCell>>,
        /// Told what the drag would do, each frame (`DiagramView::connect_drag_preview`).
        pub on_drag: RefCell<Option<OnDrag>>,
        /// A Properties row's change held until it lands, shown as a drag's would be.
        pub held: RefCell<Option<Edit>>,
        /// How far a push past the page's edge has pulled the page off it, in pixels, down
        /// positive (`geometry::Overshoot::pull`).
        pub pull: Cell<f64>,
        /// The pull let go, easing back to nothing.
        pub spring: RefCell<Option<adw::TimedAnimation>>,
    }

    // `gtk::ScrollablePolicy` has no `Default`, so the struct spells its own out.
    impl Default for DiagramView {
        fn default() -> Self {
            DiagramView {
                scroll: Adjustments::default(),
                hscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                vscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                sheet: RefCell::new(None),
                selection: RefCell::new(Vec::new()),
                marks: RefCell::new(Vec::new()),
                found: RefCell::new(Vec::new()),
                zoom: Cell::new(Zoom::Fit),
                frame: Cell::new(Frame::default()),
                laid_out: Cell::new(false),
                pending_scroll: Cell::new(None),
                tool: Cell::new(Tool::Select),
                panning: Cell::new(false),
                read_only: Cell::new(false),
                show_grid: Cell::new(false),
                editing: RefCell::new(None),
                drag: RefCell::new(None),
                preview: RefCell::new(None),
                dragged: RefCell::new((None, Vec::new())),
                moved: Cell::new(false),
                slop: Cell::new(0.0),
                pointer: Cell::new(Point::default()),
                mods: Cell::new(Mods::default()),
                at: Cell::new((0.0, 0.0)),
                grown: Cell::new((0.0, 0.0)),
                ticking: Cell::new(false),
                over: Cell::new(None),
                cache: Cache::default(),
                renders: Renders::default(),
                tint: Cell::new(Tint::FILE),
                on_edit: RefCell::new(None),
                on_zoom: RefCell::new(None),
                new_cell: RefCell::new(None),
                on_drag: RefCell::new(None),
                held: RefCell::new(None),
                pull: Cell::new(0.0),
                spring: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DiagramView {
        const NAME: &'static str = "AccentDiagramView";
        type Type = super::DiagramView;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);
    }

    impl DiagramView {
        fn adopt_h(&self, adjustment: Option<gtk::Adjustment>) {
            self.scroll.adopt(&*self.obj(), 0, adjustment, scrolled);
        }

        fn adopt_v(&self, adjustment: Option<gtk::Adjustment>) {
            self.scroll.adopt(&*self.obj(), 1, adjustment, scrolled);
        }
    }

    /// The canvas scrolled: what is on screen is drawn again, and the room a drag grew that it
    /// left goes.
    fn scrolled(view: &super::DiagramView) {
        view.melt();
        view.queue_draw();
    }

    #[glib::derived_properties]
    impl ObjectImpl for DiagramView {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj().clone();
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_focusable(true);
            obj.set_hexpand(true);
            obj.set_vexpand(true);

            crate::zoom::zoom_on_pinch(
                &obj,
                glib::clone!(
                    #[weak]
                    obj,
                    #[upgrade_or]
                    1.0,
                    move || obj.scale()
                ),
                glib::clone!(
                    #[weak]
                    obj,
                    move |zoom, at| obj.pinched(zoom, at)
                ),
            );

            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| {
                    obj.imp().over.set(Some((x, y)));
                    obj.hover(x, y);
                }
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().over.set(None)
            ));
            obj.add_controller(motion);

            // The primary button selects, moves, resizes and draws; see `start_drag`. The
            // sequence is claimed on the press: every drag here is the canvas's, and letting the
            // scrolled window have the first pixels would scroll the page under the hand.
            let drag = gtk::GestureDrag::new();
            drag.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |gesture, x, y| {
                    obj.grab_focus();
                    let state = gesture.current_event_state();
                    let started =
                        obj.start_drag(x, y, state.contains(crate::platform::PRIMARY_MODIFIER));
                    let imp = obj.imp();
                    imp.moved.set(false);
                    imp.slop.set(crate::widgets::click_slop(gesture));
                    imp.mods.set(Mods::of(state));
                    imp.pointer.set(obj.page_at(x, y));
                    if started.is_some() {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                    }
                    *imp.drag.borrow_mut() = started;
                }
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                move |gesture, dx, dy| {
                    let imp = obj.imp();
                    let Some((x0, y0)) = gesture.start_point() else {
                        return;
                    };
                    if dx.hypot(dy) > imp.slop.get() {
                        imp.moved.set(true);
                    }
                    imp.mods.set(Mods::of(gesture.current_event_state()));
                    let pan = match imp.drag.borrow().as_ref() {
                        Some(Drag::Pan { scroll }) => Some(*scroll),
                        _ => None,
                    };
                    match pan {
                        Some((sx, sy)) => obj.set_scroll((sx - dx, sy - dy)),
                        None => {
                            imp.at.set((x0 + dx, y0 + dy));
                            imp.pointer.set(obj.page_at(x0 + dx, y0 + dy));
                            if imp.moved.get() {
                                obj.edge_scroll();
                            }
                        }
                    }
                    obj.queue_draw();
                }
            ));
            drag.connect_drag_end(glib::clone!(
                #[weak]
                obj,
                move |gesture, dx, dy| {
                    let imp = obj.imp();
                    let Some(drag) = imp.drag.borrow_mut().take() else {
                        return;
                    };
                    let Some((x0, y0)) = gesture.start_point() else {
                        return;
                    };
                    let moved = imp.moved.replace(false) || dx.hypot(dy) > imp.slop.get();
                    let mods = Mods::of(gesture.current_event_state());
                    obj.end_drag(drag, x0 + dx, y0 + dy, moved, mods);
                    imp.preview.take();
                    obj.melt();
                    obj.queue_draw();
                }
            ));
            obj.add_controller(drag.clone());

            // The middle button pans, as it does in draw.io.
            let pan = gtk::GestureDrag::builder().button(2).build();
            pan.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |_, _, _| {
                    *obj.imp().drag.borrow_mut() = Some(Drag::Pan {
                        scroll: obj.scroll(),
                    });
                    obj.set_cursor_from_name(Some("grabbing"));
                }
            ));
            pan.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                move |_, dx, dy| {
                    let scroll = match obj.imp().drag.borrow().as_ref() {
                        Some(Drag::Pan { scroll }) => *scroll,
                        _ => return,
                    };
                    obj.set_scroll((scroll.0 - dx, scroll.1 - dy));
                }
            ));
            pan.connect_drag_end(glib::clone!(
                #[weak]
                obj,
                move |_, _, _| {
                    obj.imp().drag.borrow_mut().take();
                    obj.set_cursor_from_name(None);
                }
            ));
            obj.add_controller(pan);

            // A double click edits the label of what is under it, innermost first: a shape in a
            // group, not the group. Grouped with the drag, which claims every press: a gesture
            // in a group of its own would have each press denied and never count to two.
            let click = gtk::GestureClick::new();
            click.connect_pressed(glib::clone!(
                #[weak]
                obj,
                move |_, n, x, y| {
                    if n != 2 || obj.imp().read_only.get() {
                        return;
                    }
                    let Some(sheet) = obj.sheet() else { return };
                    // On a waypoint's handle it takes the waypoint away and on an elbow's it
                    // turns the elbow the other way, as draw.io's do (`dblClickRemoveEnabled`,
                    // `mxElbowEdgeHandler.createVirtualBend`), and the drag its second press
                    // began goes with it.
                    let handle = obj.removed_waypoint(x, y, false);
                    if let Some(edit) = handle.or_else(|| obj.flipped_elbow(x, y)) {
                        glib::idle_add_local_once(move || {
                            obj.imp().drag.take();
                            obj.emit(edit);
                        });
                        return;
                    }
                    let p = obj.page_at(x, y);
                    // ponytail: a label found by its painted text only when nothing else is
                    // under the pointer; walking both in one paint order is the upgrade if a
                    // label over a shape should win.
                    let hit = sheet
                        .scene
                        .hit(p, TOLERANCE / obj.scale())
                        .or_else(|| obj.imp().cache.label_at(&sheet.scene.prims, p));
                    // After the press is done with: the drag that shares it takes the keyboard for
                    // the canvas, and would take it from an editor opened here.
                    if let Some(id) = hit.map(str::to_string) {
                        glib::idle_add_local_once(move || obj.emit(Edit::Label(id)));
                    }
                }
            ));
            obj.add_controller(click.clone());
            click.group_with(&drag);
        }
    }

    impl WidgetImpl for DiagramView {
        /// The content decides its own size, and the scrolled window gives it what it has.
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, _width: i32, _height: i32, _baseline: i32) {
            self.obj().relayout();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(sheet) = obj.sheet() else { return };
            let frame = self.frame.get();
            let (sx, sy) = obj.shown_scroll();
            let (w, h) = (f64::from(obj.width()), f64::from(obj.height()));
            snapshot.save();
            snapshot.translate(&graphene::Point::new(-sx as f32, -sy as f32));

            // The sheet, or with none the whole canvas in the page's colour, as draw.io's.
            let tint = self.tint.get();
            let paper = tint.colour(sheet.scene.background.unwrap_or(Color::WHITE));
            match sheet.page_rect {
                Some(r) => {
                    let page = paint::grect(&frame.rect(&r));
                    snapshot.append_color(&paint::rgba(paper), &page);
                    let edge = theme::at(obj.color(), theme::PAGE_EDGE_ALPHA);
                    snapshot.append_border(
                        &gsk::RoundedRect::from_rect(page, 0.0),
                        &[1.0; 4],
                        &[edge; 4],
                    );
                }
                None => {
                    let canvas = graphene::Rect::new(sx as f32, sy as f32, w as f32, h as f32);
                    snapshot.append_color(&paint::rgba(paper), &canvas);
                }
            }

            // Only what is on screen, a prim's box being known from when the page was shown.
            let near = frame.to_page(Point::new(sx, sy));
            let visible = Rect::new(near.x, near.y, w / frame.scale, h / frame.scale);
            // The grid, while anything is moved, resized, turned or drawn, an arrow's ends and
            // bends included, or always with Show Grid on, except on a page presented.
            let placing = self.moved.get()
                && !matches!(
                    self.drag.borrow().as_ref(),
                    None | Some(Drag::Band { .. } | Drag::Pan { .. })
                );
            let shown = placing || (self.show_grid.get() && !self.read_only.get());
            if let Some(step) = obj.grid(false).filter(|_| shown)
                && let Some(area) = intersection(&visible, &sheet.page_rect.unwrap_or(visible))
            {
                paint::grid(snapshot, &frame, area, step, paper);
            }

            // The page as a drag under way would leave it, or as it is.
            obj.update_preview(&sheet);
            let preview = self.preview.borrow();
            let (prims, bounds, cache) = match preview.as_ref() {
                Some(Preview::Live(live)) => (&live.scene.prims, &live.bounds, &live.cache),
                _ => (&sheet.scene.prims, &sheet.bounds, &self.cache),
            };
            cache.begin(
                self.renders
                    .frame(obj.upcast_ref(), Rect::new(sx, sy, w, h)),
            );
            cache.declare(prims);
            // The label being edited, none while it is empty, a text its stencil draws staying.
            let editing = self.editing.borrow();
            let hidden = editing
                .as_ref()
                .and_then(|id| prims.iter().position(|p| p.is_label_of(id)));
            let meets = |i: usize, r: &Rect| bounds[i].intersects(r) && Some(i) != hidden;
            for (i, prim) in prims.iter().enumerate() {
                if meets(i, &visible) {
                    paint::prim(snapshot, obj.upcast_ref(), i, prim, &frame, cache, tint);
                }
            }
            obj.paint_found(snapshot, prims, meets, &visible, cache, tint);
            self.renders.ask(cache.end(), obj.upcast_ref());
            obj.paint_marks(snapshot, &frame, &visible);
            obj.paint_overlays(snapshot, &sheet, &frame);
            snapshot.restore();
        }
    }

    impl ScrollableImpl for DiagramView {}
}
