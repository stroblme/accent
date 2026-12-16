//! Show geometry edits live during moves, resizes, rotations and drawing, rerouting edges
//! on a copied page once per pointer-changing frame (`mxGraphHandler.livePreview`,
//! `mxVertexHandler.livePreview`, `mxConnectionHandler.livePreview`, Graph.js 33981). Moves
//! above [`MAX_LIVE`] cells show only a box, matching draw.io, to bound preview work.

use accent_drawio::edit::{self, Moving};
use accent_drawio::{Page, Point, Rect, Scene};
use gtk::subclass::prelude::*;

use super::{DiagramView, Edit, MakeCell, NewCell};
use crate::diagram::geometry::Sheet;
use crate::diagram::paint::Cache;
use crate::diagram::props;

/// The most cells a move shows live, those inside the moved ones counted
/// (`mxGraphHandler.maxLivePreview`, Graph.js 26825).
const MAX_LIVE: usize = 32;

/// The id a cell being drawn has until its release gives it one, which no draw.io id is.
const DRAFT: &str = "accent-draft";

/// What a drag shows from its first frame past the slop to its release.
pub(super) enum Preview {
    /// The page as the drag would leave it.
    Live(Box<Live>),
    /// A move of more than [`MAX_LIVE`] cells, or a `copy`, which draw.io shows no live preview
    /// of either (`mxGraphHandler.mouseMove`): its box moves, the cells stay.
    Boxed { copy: bool },
}

pub(super) struct Live {
    /// Initial page with moved edges disconnected from stationary terminals;
    /// prepare once because this is independent of drag distance.
    base: Page,
    moving: Option<Moving>,
    /// The edit [`Live::scene`] shows; `None` until the first frame.
    pub shown: Option<Edit>,
    /// The page as that edit leaves it, its groups fitted to what it moved in them.
    pub page: Page,
    pub scene: Scene,
    /// Per prim, in page units: what culling tests against.
    pub bounds: Vec<Rect>,
    /// The scene's labels and pictures as laid out for it, its prims numbered apart from the
    /// sheet's.
    pub cache: Cache,
}

impl Preview {
    fn start(sheet: &Sheet, edit: &Edit) -> Preview {
        let mut base = sheet.page.clone();
        let moving = match edit {
            Edit::Move { ids, .. } => match edit::start_move(&mut base, ids, &sheet.scene) {
                Ok(moving) if moving.count <= MAX_LIVE => Some(moving),
                _ => return Preview::Boxed { copy: false },
            },
            Edit::Copy { .. } => return Preview::Boxed { copy: true },
            _ => None,
        };
        Preview::Live(Box::new(Live {
            base,
            moving,
            shown: None,
            page: Page::default(),
            scene: Scene::default(),
            bounds: Vec::new(),
            cache: Cache::default(),
        }))
    }
}

impl Live {
    /// Skip unchanged edits when grid snapping holds the pointer in place. Reuse
    /// layouts from the previous frame, or sheet on the first, for unchanged prims. A new cell
    /// is made as `new_cell` says the tab will make it.
    fn show(
        &mut self,
        edit: &Edit,
        sheet: &Sheet,
        sheet_cache: &Cache,
        new_cell: Option<&MakeCell>,
    ) {
        if self.shown.as_ref() == Some(edit) {
            return;
        }
        let mut page = self.base.clone();
        let new = new_cell.and_then(|f| f(edit));
        let applied = apply(&mut page, edit, self.moving.as_ref(), &sheet.scene, new);
        if let Err(e) = applied {
            tracing::debug!("diagram preview refused: {e}");
        }
        edit::fit_groups(&self.base, &mut page);
        let scene = accent_drawio::scene_with(&page, &sheet.ctx);
        let cache = match self.shown {
            None => sheet_cache.carried(&sheet.scene.prims, &scene.prims),
            Some(_) => self.cache.carried(&self.scene.prims, &scene.prims),
        };
        self.bounds = scene.prims.iter().map(|p| p.bounds()).collect();
        self.scene = scene;
        self.page = page;
        self.cache = cache;
        self.shown = Some(edit.clone());
    }
}

/// What the tab does to the page on the drag's release (`DiagramTab::apply`), on a copy: a move
/// as the second half `start_move` left for it, a new cell `new` under an id of its own.
fn apply(
    page: &mut Page,
    edit: &Edit,
    moving: Option<&Moving>,
    drawn: &Scene,
    new: Option<NewCell>,
) -> Result<(), accent_drawio::Error> {
    match edit {
        Edit::Add { rect, .. } => new.map_or(Ok(()), |n| {
            let label = crate::diagram::tools::label(&n.style);
            edit::add_vertex(page, DRAFT, &n.layer, *rect, &n.style, label)
        }),
        Edit::Connect { source, target } => new.map_or(Ok(()), |n| {
            let (s, t) = (
                (source.0.as_deref(), source.1),
                (target.0.as_deref(), target.1),
            );
            edit::add_edge(page, DRAFT, &n.layer, s, t, &n.style)
        }),
        Edit::Move { delta, .. } => {
            if let Some(moving) = moving {
                moving.shift(page, delta.x, delta.y);
            }
            Ok(())
        }
        Edit::Resize { id, rect, alone } => edit::resize(page, id, *rect, *alone),
        Edit::Points { id, points } => edit::set_points(page, id, points),
        Edit::LabelAt { id, at } => {
            let route = drawn.route(id).unwrap_or_default();
            edit::move_label(page, id, route, *at)
        }
        Edit::End { id, source, end } => {
            edit::set_end(page, id, *source, (end.0.as_deref(), end.1), end.2.as_ref())
        }
        Edit::Rotate { id, degrees } => {
            let value = props::rotation(*degrees);
            let ids = std::slice::from_ref(id);
            edit::set_styles(page, ids, &[("rotation", value.as_deref())])
        }
        Edit::Turn {
            id,
            centre,
            degrees,
        } => edit::turn_edge(page, id, *centre, *degrees),
        _ => Ok(()),
    }
}

impl DiagramView {
    /// The route edge `id` takes once `edit` is made: the live preview's, brought to `edit` if
    /// no frame has shown it yet.
    pub(super) fn route_after(&self, edit: &Edit, id: &str) -> Option<Vec<Point>> {
        let imp = self.imp();
        let sheet = self.sheet()?;
        let mut preview = imp.preview.borrow_mut();
        let preview = preview.get_or_insert_with(|| Preview::start(&sheet, edit));
        let Preview::Live(live) = preview else {
            return None;
        };
        live.show(edit, &sheet, &imp.cache, imp.new_cell.borrow().as_ref());
        live.scene.route(id).map(<[Point]>::to_vec)
    }

    /// Bring the preview up to the pointer, once a frame: started on the first frame a move, a
    /// resize, a turn or a drawing is past the slop, gone once none is. With no drag it shows
    /// what a Properties row holds.
    pub(super) fn update_preview(&self, sheet: &Sheet) {
        let imp = self.imp();
        let dragged = match imp.drag.borrow().as_ref() {
            Some(drag) if imp.moved.get() => {
                self.drag_edit(drag, imp.pointer.get(), imp.mods.get())
            }
            _ => (None, Vec::new()),
        };
        let edit = dragged.0.clone();
        imp.dragged.replace(dragged);
        if let Some(f) = imp.on_drag.borrow().as_ref() {
            f(edit.as_ref());
        }
        // A drag takes over from the row's change, whose preview was started for it alone.
        if edit.is_some() && imp.held.take().is_some() {
            imp.preview.take();
        }
        let edit = edit.or_else(|| imp.held.borrow().clone());
        let mut preview = imp.preview.borrow_mut();
        let Some(edit) = edit else {
            *preview = None;
            return;
        };
        // A move turned into a copy by the primary modifier, or back, starts again.
        let copy = matches!(edit, Edit::Copy { .. });
        if match preview.as_ref() {
            Some(Preview::Live(_)) => copy,
            Some(Preview::Boxed { copy: was }) => *was != copy,
            None => false,
        } {
            *preview = None;
        }
        let preview = preview.get_or_insert_with(|| Preview::start(sheet, &edit));
        if let Preview::Live(live) = preview {
            live.show(&edit, sheet, &imp.cache, imp.new_cell.borrow().as_ref());
        }
    }
}

#[cfg(feature = "bench")]
impl DiagramView {
    /// Paint one frame of a move of `ids` by `delta` (with none, of no drag at all), as the
    /// frame clock would: the time the preview took to catch up, and the whole snapshot, in ms.
    pub fn bench_move(
        &self,
        ids: &[accent_drawio::CellId],
        delta: Option<accent_drawio::Point>,
    ) -> (f64, f64) {
        use gtk::prelude::*;
        let imp = self.imp();
        let Some(sheet) = self.sheet() else {
            return (0.0, 0.0);
        };
        match delta {
            Some(delta) => {
                *imp.drag.borrow_mut() = Some(super::drag::Drag::Move {
                    from: accent_drawio::Point::default(),
                    ids: ids.to_vec(),
                    click: None,
                    bounds: accent_drawio::Rect::default(),
                    guides: Vec::new(),
                });
                imp.moved.set(true);
                imp.mods.set(super::drag::Mods {
                    free: true,
                    ..Default::default()
                });
                imp.pointer.set(delta);
            }
            None => {
                imp.drag.take();
            }
        }
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1e3;
        let started = std::time::Instant::now();
        self.update_preview(&sheet);
        let update = ms(started);
        let started = std::time::Instant::now();
        let snapshot = gtk::Snapshot::new();
        // The widget's own paint, which GTK would otherwise answer from the frame before.
        WidgetImpl::snapshot(imp, &snapshot);
        let _ = snapshot.to_node();
        (update, ms(started))
    }
}
