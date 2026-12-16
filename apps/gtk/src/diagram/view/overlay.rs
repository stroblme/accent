//! Draw canvas overlays for marked changes, selection, handles, connection points and active
//! drags.

use std::collections::HashSet;

use accent_drawio::diff::Kind;
use accent_drawio::geom::{self, rotate};
use accent_drawio::guide;
use accent_drawio::{CellId, Color, Point, Prim, Rect, Scene};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, graphene, gsk};

use super::drag::Drag;
use super::preview::{Live, Preview};
use super::{DiagramView, Edit};
use crate::diagram::geometry::{self, Frame, HANDLE, Handle, Sheet, TOLERANCE};
use crate::diagram::paint;
use crate::diagram::tools::Tool;
use crate::{diff, theme};

/// How strong a faded handle is drawn: a virtual bend, or a handle of an edge with no waypoints
/// of its own (draw.io's `virtualBendOpacity`, 40).
const FADED_ALPHA: f32 = 0.4;

/// How wide a change's mark is lined, in pixels, and the one Next Change is at.
const MARK_WIDTH: f32 = 2.0;
const CURRENT_WIDTH: f32 = 3.0;
/// How wide the wash along a changed arrow is, in pixels.
const TRACE_WIDTH: f32 = 6.0;

impl DiagramView {
    /// The changes marked on the page ([`DiagramView::set_marks`]) that are on screen: a shape
    /// framed and washed in the hue of what happened to it, an arrow traced along its route. They
    /// are the window's own chrome, so the diagram's tint leaves them as they are.
    pub(super) fn paint_marks(&self, snapshot: &gtk::Snapshot, frame: &Frame, visible: &Rect) {
        let marks = self.imp().marks.borrow();
        let ink = self.color();
        // How far a trace reaches past its route, in page units.
        let reach = f64::from(TRACE_WIDTH) / frame.scale;
        let shown = marks.iter().filter(|m| {
            geom::bounding_box(&m.rect, m.rotation)
                .grow(reach)
                .intersects(visible)
        });
        for mark in shown {
            let hue = match mark.kind {
                Kind::Added => diff::ADDED_HUE,
                Kind::Removed => diff::REMOVED_HUE,
                Kind::Changed(_) => diff::WARNING_HUE,
            };
            let (line, wash) = (
                diff::tint(hue, ink, 1.0),
                diff::tint(hue, ink, diff::CHANGE_ALPHA),
            );
            let lined = gsk::Stroke::new(match mark.current {
                true => CURRENT_WIDTH,
                false => MARK_WIDTH,
            });
            match &mark.route {
                Some(route) => {
                    let builder = gsk::PathBuilder::new();
                    for (i, at) in route.iter().enumerate() {
                        let c = frame.to_content(*at);
                        match i {
                            0 => builder.move_to(c.x as f32, c.y as f32),
                            _ => builder.line_to(c.x as f32, c.y as f32),
                        }
                    }
                    let path = builder.to_path();
                    let traced = gsk::Stroke::new(TRACE_WIDTH);
                    traced.set_line_cap(gsk::LineCap::Round);
                    traced.set_line_join(gsk::LineJoin::Round);
                    snapshot.append_stroke(&path, &traced, &wash);
                    lined.set_line_join(gsk::LineJoin::Round);
                    snapshot.append_stroke(&path, &lined, &line);
                }
                None => {
                    let path = turned_path(frame, &mark.rect, mark.rotation);
                    snapshot.append_fill(&path, gsk::FillRule::Winding, &wash);
                    snapshot.append_stroke(&path, &lined, &line);
                }
            }
        }
    }

    /// The find bar's hits ([`DiagramView::set_found`]) on screen, each its label's text block
    /// painted again as a PDF's match is: what lies there, the prims that `meet` it and the paper
    /// under them, taken by the PDF's colour matrix to the scheme's `search-match` colours, the
    /// paper to the match background and the ink to the match foreground, so a label reads as a
    /// matched word does in a note, a light one on a dark fill as well. One pass for every block,
    /// as a PDF paints its page's matches.
    pub(super) fn paint_found(
        &self,
        snapshot: &gtk::Snapshot,
        prims: &[Prim],
        meets: impl Fn(usize, &Rect) -> bool,
        visible: &Rect,
        cache: &paint::Cache,
        tint: paint::Tint,
    ) {
        let found = self.imp().found.borrow();
        let found: HashSet<&str> = found.iter().map(String::as_str).collect();
        // A hit's own label whatever its bounds, an edge label's being only its anchor.
        let hit = |i: usize, prim: &Prim| {
            meets(i, visible) && found.contains(prim.cell()) && prim.is_label_of(prim.cell())
        };
        let blocks: Vec<Rect> = (prims.iter().enumerate())
            .filter(|(i, prim)| hit(*i, prim))
            .filter_map(|(i, _)| cache.label_box(i))
            .collect();
        let Some(area) = blocks.iter().copied().reduce(|a, b| a.union(&b)) else {
            return;
        };
        let Some((background, foreground)) = crate::editor::scheme_match_look() else {
            return;
        };
        let [paper, ink] = [Color::WHITE, Color::BLACK].map(|c| {
            let c = tint.colour(c);
            [c.r, c.g, c.b]
        });
        let theme = accent_core::pdf::Theme::Recolour { paper, ink };
        let (matrix, offset) = crate::pdf::view::match_matrix(theme, background, foreground);
        let page = self.sheet().and_then(|sheet| sheet.scene.background);
        let page = paint::rgba(tint.colour(page.unwrap_or(Color::WHITE)));
        let frame = self.imp().frame.get();
        let path = gsk::PathBuilder::new();
        for block in &blocks {
            path.add_rect(&paint::grect(&frame.rect(block)));
        }
        snapshot.push_fill(&path.to_path(), gsk::FillRule::Winding);
        snapshot.push_color_matrix(
            &graphene::Matrix::from_float(matrix),
            &graphene::Vec4::from_float(offset),
        );
        snapshot.append_color(&page, &paint::grect(&frame.rect(&area)));
        let under = |i: usize, prim: &Prim| hit(i, prim) || meets(i, &area);
        for (i, prim) in prims.iter().enumerate().filter(|(i, prim)| under(*i, prim)) {
            paint::prim(snapshot, self.upcast_ref(), i, prim, &frame, cache, tint);
        }
        snapshot.pop();
        snapshot.pop();
    }

    /// The selection, its handles and whatever a drag is doing, over the page.
    pub(super) fn paint_overlays(&self, snapshot: &gtk::Snapshot, sheet: &Sheet, frame: &Frame) {
        let imp = self.imp();
        let accent = theme::accent();
        // Borrowed, not cloned: this runs every frame, and nothing it calls changes either.
        let drag = imp.drag.borrow();
        let pointer = imp.pointer.get();
        let selection = imp.selection.borrow();
        let moving = matches!(drag.as_ref(), Some(Drag::Move { .. } | Drag::Rotate { .. }))
            && imp.moved.get();
        let preview = imp.preview.borrow();
        let live = match preview.as_ref() {
            Some(Preview::Live(live)) => Some(&**live),
            _ => None,
        };
        let overlay = Overlay {
            snapshot,
            frame,
            sheet,
            live,
            // An edge is where the page on screen draws it.
            drawn: live.map_or(&sheet.scene, |live| &live.scene),
            shown: live.and_then(|live| live.shown.as_ref()),
            accent,
            faded: theme::at(accent, FADED_ALPHA),
        };
        overlay.selection_frames(&selection);
        overlay.edge_handles(self, &selection, moving);
        overlay.shape_handles(&selection, moving);
        if imp.tool.get() == Tool::Connector || matches!(drag.as_ref(), Some(Drag::End { .. })) {
            overlay.anchors(pointer);
        }
        if let Some(drag) = drag.as_ref().filter(|_| imp.moved.get()) {
            overlay.drag(self, drag, preview.as_ref(), pointer);
        }
    }
}

/// What [`DiagramView::paint_overlays`] paints over the page with, a frame's worth.
struct Overlay<'a> {
    snapshot: &'a gtk::Snapshot,
    frame: &'a Frame,
    sheet: &'a Sheet,
    /// Where the live preview has the selection: its frames and handles go with it, as draw.io's
    /// do (`mxGraphHandler.redrawHandles`).
    live: Option<&'a Live>,
    /// The scene on screen, the preview's or the sheet's, and the edit the preview shows.
    drawn: &'a Scene,
    shown: Option<&'a Edit>,
    accent: gdk::RGBA,
    /// The accent of a faded handle and of the open group.
    faded: gdk::RGBA,
}

impl Overlay<'_> {
    /// Screen rectangle `r`, outlined a pixel wide in the accent.
    fn outline(&self, r: &Rect) {
        let (snapshot, accent) = (self.snapshot, self.accent);
        snapshot.append_border(
            &gsk::RoundedRect::from_rect(paint::grect(r), 0.0),
            &[1.0; 4],
            &[accent; 4],
        );
    }

    /// A page rectangle turned `rotation` degrees, outlined on screen in `colour`, solid or
    /// `dashed` as the PDF Select tool dashes each of several items.
    fn turned(&self, r: &Rect, rotation: f64, dashed: bool, colour: &gdk::RGBA) {
        let (snapshot, frame) = (self.snapshot, self.frame);
        if rotation == 0.0 && !dashed {
            return self.outline(&frame.rect(r));
        }
        let stroke = gsk::Stroke::new(1.0);
        if dashed {
            stroke.set_dash(&[3.0, 3.0]);
        }
        snapshot.append_stroke(&turned_path(frame, r, rotation), &stroke, colour);
    }

    /// Cell `id`'s page rectangle `r` and turn as the preview's edit leaves them.
    fn placed(&self, id: &str, r: Rect) -> (Rect, f64) {
        let sheet = self.sheet;
        match self.shown {
            Some(Edit::Move { ids, delta }) if ids.iter().any(|m| sheet.is_within(id, m)) => {
                (r.translate(delta.x, delta.y), sheet.rotation(id))
            }
            Some(Edit::Resize {
                id: resized, rect, ..
            }) if resized == id => (*rect, sheet.rotation(id)),
            Some(Edit::Rotate {
                id: turned,
                degrees,
            }) if turned == id => (r, *degrees),
            _ => (r, sheet.rotation(id)),
        }
    }

    /// Each cell's frame where it is drawn now, just outside its ink (`Sheet::padding`), and
    /// how far it is turned.
    fn framed(&self, id: &str) -> Option<(Rect, f64)> {
        let sheet = self.sheet;
        let (r, rotation) = match self.shown {
            // A line being turned shows its frame turned with it, as a shape's does.
            Some(Edit::Turn {
                id: line, degrees, ..
            }) if line == id => (sheet.frame_of(id)?, *degrees),
            _ if sheet.is_edge(id) => (self.drawn.bounds_of(id)?, 0.0),
            _ => self.placed(id, sheet.frame_of(id)?),
        };
        Some((r.grow(sheet.padding(id)), rotation))
    }

    /// A shape's handle, a square at page point `at`.
    fn square(&self, at: Point) {
        let (snapshot, frame, accent) = (self.snapshot, self.frame, self.accent);
        let at = frame.to_content(at);
        let square = Rect::new(at.x - HANDLE / 2.0, at.y - HANDLE / 2.0, HANDLE, HANDLE);
        snapshot.append_color(&accent, &paint::grect(&square));
    }

    /// An edge's handle, a dot at page point `at` in `colour`.
    fn dot(&self, at: Point, colour: &gdk::RGBA) {
        let (snapshot, frame) = (self.snapshot, self.frame);
        let c = frame.to_content(at);
        let builder = gsk::PathBuilder::new();
        builder.add_circle(
            &graphene::Point::new(c.x as f32, c.y as f32),
            (HANDLE / 2.0) as f32,
        );
        snapshot.append_fill(&builder.to_path(), gsk::FillRule::Winding, colour);
    }

    /// An edge label's handle, a diamond at page point `at`.
    fn diamond(&self, at: Point) {
        let (snapshot, frame, accent) = (self.snapshot, self.frame, self.accent);
        let c = frame.to_content(at);
        let (x, y, r) = (c.x as f32, c.y as f32, (HANDLE / 2.0 + 1.0) as f32);
        let builder = gsk::PathBuilder::new();
        builder.move_to(x, y - r);
        builder.line_to(x + r, y);
        builder.line_to(x, y + r);
        builder.line_to(x - r, y);
        builder.close();
        snapshot.append_fill(&builder.to_path(), gsk::FillRule::Winding, &accent);
    }

    /// As the PDF Select tool frames what it holds: one cell in a solid box, several each in a
    /// dashed one and all of them in a solid box round the lot.
    fn selection_frames(&self, selection: &[CellId]) {
        let (frame, sheet, accent, faded) = (self.frame, self.sheet, self.accent, self.faded);
        // The group the selection is inside, dashed in the faded accent: quieter than what is
        // selected (user decision 2026-11-15), and fitted live to what is dragged in it.
        let open = sheet.open_group(selection);
        let fitted = |g: &str| {
            let page = &self.live?.page;
            let r = accent_drawio::edit::bounds(page, page.cell(g)?)?;
            Some((r.grow(sheet.padding(g)), sheet.rotation(g)))
        };
        if let Some((r, rotation)) = open.and_then(|g| fitted(&g).or_else(|| self.framed(&g))) {
            self.turned(&r, rotation, true, &faded);
        }
        let several = selection.len() > 1;
        let mut all: Option<Rect> = None;
        for (r, rotation) in selection.iter().filter_map(|id| self.framed(id)) {
            self.turned(&r, rotation, several, &accent);
            let around = geom::bounding_box(&r, rotation);
            all = Some(all.map_or(around, |a| a.union(&around)));
        }
        if let Some(all) = all.filter(|_| several) {
            self.outline(&frame.rect(&all));
        }
    }

    /// An edge's handles are draw.io's: dots, faded ones for a virtual bend or an edge with no
    /// waypoints of its own, and a diamond for its label. Every selected edge carries them, where
    /// it is drawn now, unless a move or a turn is under way.
    fn edge_handles(&self, view: &DiagramView, selection: &[CellId], moving: bool) {
        let (sheet, drawn, shown) = (self.sheet, self.drawn, self.shown);
        let (accent, faded) = (self.accent, self.faded);
        for id in selection
            .iter()
            .filter(|id| sheet.is_edge(id) && !sheet.is_pinned(id))
        {
            let Some(route) = drawn.route(id).filter(|_| !moving) else {
                continue;
            };
            if let Some(at) = view.label_handle(sheet, id, route) {
                self.diamond(match shown {
                    Some(Edit::LabelAt { id: moved, at }) if moved == id => *at,
                    _ => at,
                });
            }
            for (_, at, dim) in sheet.knobs(id, route) {
                self.dot(at, if dim { &faded } else { &accent });
            }
            for at in [route.first(), route.last()].into_iter().flatten() {
                self.dot(*at, &accent);
            }
        }
    }

    /// A lone shape's eight handles on its frame, a line's being the dots above, and the ring
    /// of either; several cells carry none (user decision 2026-11-10).
    fn shape_handles(&self, selection: &[CellId], moving: bool) {
        let (snapshot, frame, sheet, accent) = (self.snapshot, self.frame, self.sheet, self.accent);
        if let [id] = selection
            && let Some((r, rotation)) = self.framed(id)
            && !sheet.is_pinned(id)
            && !moving
        {
            for h in Handle::ALL.into_iter().filter(|_| sheet.is_resizable(id)) {
                self.square(rotate(h.at(&r), r.centre(), rotation));
            }
            // The rotate handle, a ring beyond the top-right corner, turned with the frame.
            if sheet.is_turnable(id) {
                let b = frame.rect(&r);
                let at = rotate(geometry::rotate_handle(&b), b.centre(), rotation);
                let ring = gsk::PathBuilder::new();
                ring.add_circle(
                    &graphene::Point::new(at.x as f32, at.y as f32),
                    (HANDLE / 2.0) as f32,
                );
                snapshot.append_stroke(&ring.to_path(), &gsk::Stroke::new(1.5), &accent);
            }
        }
    }

    /// The connector in hand, or an edge's end: the shape under the `pointer` shows its
    /// connection points as draw.io's small crosses, and the one an end would pin to is lit.
    fn anchors(&self, pointer: Point) {
        let (snapshot, frame, sheet, accent) = (self.snapshot, self.frame, self.sheet, self.accent);
        let (tolerance, reach) = (TOLERANCE / frame.scale, HANDLE / frame.scale);
        let near = sheet.anchor_near(pointer, reach);
        let shape = match &near {
            Some((id, ..)) => Some(id.clone()),
            None => sheet.vertex_at(pointer, tolerance),
        };
        let arm = (HANDLE / 2.0 - 1.0) as f32;
        for (at, _) in shape.as_deref().map_or(&[][..], |id| sheet.anchors_of(id)) {
            let c = frame.to_content(*at);
            let (x, y) = (c.x as f32, c.y as f32);
            let builder = gsk::PathBuilder::new();
            builder.move_to(x - arm, y - arm);
            builder.line_to(x + arm, y + arm);
            builder.move_to(x + arm, y - arm);
            builder.line_to(x - arm, y + arm);
            snapshot.append_stroke(&builder.to_path(), &gsk::Stroke::new(1.5), &accent);
            if near.as_ref().is_some_and(|n| n.1 == *at) {
                let lit = Rect::new(c.x - HANDLE / 2.0, c.y - HANDLE / 2.0, HANDLE, HANDLE);
                let tint = theme::at(accent, theme::HIGHLIGHT_ALPHA);
                snapshot.append_color(&tint, &paint::grect(&lit));
            }
        }
    }

    /// What `drag`, past its slop, shows over the page with the pointer at `pointer`.
    fn drag(&self, view: &DiagramView, drag: &Drag, preview: Option<&Preview>, pointer: Point) {
        let (snapshot, frame, sheet, accent) = (self.snapshot, self.frame, self.sheet, self.accent);
        let mods = view.imp().mods.get();
        match drag {
            Drag::Move {
                from,
                ids,
                bounds,
                guides,
                ..
            } => {
                let (d, lines) = view.move_delta(*from, pointer, bounds, guides, mods);
                // A copy, or too many cells to show live: their box moves, dashed as draw.io's
                // preview shape is (`mxGraphHandler.createPreviewShape`).
                let moved = ids.iter().filter_map(|id| sheet.frame_of(id));
                if matches!(preview, Some(Preview::Boxed { .. }))
                    && let Some(r) = moved.reduce(|a, b| a.union(&b))
                {
                    let builder = gsk::PathBuilder::new();
                    builder.add_rect(&paint::grect(&frame.rect(&r.translate(d.x, d.y))));
                    let stroke = gsk::Stroke::new(1.0);
                    stroke.set_dash(&[3.0, 3.0]);
                    snapshot.append_stroke(&builder.to_path(), &stroke, &accent);
                }
                guide_lines(snapshot, frame, &lines, &accent);
            }
            Drag::Band { from, .. } => {
                let r = frame.rect(&Rect::from_corners(*from, pointer));
                snapshot.append_color(
                    &theme::at(accent, theme::HIGHLIGHT_ALPHA),
                    &paint::grect(&r),
                );
                self.outline(&r);
            }
            // The shape being drawn is on the page, framed as it will be once selected.
            Drag::Draw { .. } => {
                if let Some(Edit::Add { rect, .. }) = self.shown {
                    self.outline(&frame.rect(rect));
                }
            }
            Drag::Resize {
                from,
                handle,
                rect,
                rotation,
                guides,
                fixed,
                ..
            } => {
                let delta = Point::new(pointer.x - from.x, pointer.y - from.y);
                let (_, lines) =
                    view.resize_to(rect, *rotation, *handle, delta, guides, mods, *fixed);
                guide_lines(snapshot, frame, &lines, &accent);
            }
            Drag::Rotate { .. }
            | Drag::Connect { .. }
            | Drag::End { .. }
            | Drag::Knob { .. }
            | Drag::Label { .. }
            | Drag::Pan { .. } => {}
        }
    }
}

/// Page rectangle `r` turned `rotation` degrees about its middle, as a closed path on screen.
fn turned_path(frame: &Frame, r: &Rect, rotation: f64) -> gsk::Path {
    let builder = gsk::PathBuilder::new();
    for (i, corner) in geom::corners(r, r.centre(), rotation)
        .into_iter()
        .enumerate()
    {
        let c = frame.to_content(corner);
        match i {
            0 => builder.move_to(c.x as f32, c.y as f32),
            _ => builder.line_to(c.x as f32, c.y as f32),
        }
    }
    builder.close();
    builder.to_path()
}

/// The guides, a pixel wide whatever the zoom.
fn guide_lines(snapshot: &gtk::Snapshot, frame: &Frame, lines: &[guide::Line], colour: &gdk::RGBA) {
    if lines.is_empty() {
        return;
    }
    let builder = gsk::PathBuilder::new();
    for (a, b) in lines {
        let (a, b) = (frame.to_content(*a), frame.to_content(*b));
        builder.move_to(a.x as f32, a.y as f32);
        builder.line_to(b.x as f32, b.y as f32);
    }
    snapshot.append_stroke(&builder.to_path(), &gsk::Stroke::new(1.0), colour);
}
