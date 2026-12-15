//! Changing a diagram, with undo.

use std::collections::{HashMap, HashSet};

use crate::Error;
use crate::geom::{Point, Rect, relative_ccw};
use crate::model::{Cell, CellId, File, Geometry, Page, guid, set_attr};
use crate::route::Constraint;
use crate::scene::Scene;
use crate::style::{EDGE_LOOK, LOOK, Style, TEXT_LOOK};

mod fit;

pub(crate) use fit::{Cells, moved_by, transparent_all};
pub use fit::{Placed, bounds, fit_groups, is_transparent};
use fit::{group_bounds, shift};

/// Where [`Editor::reorder`] moves cells among their siblings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZOrder {
    ToFront,
    ToBack,
    Forward,
    Backward,
}

/// Undo steps kept, as many as draw.io keeps (`mxUndoManager`'s default size).
const UNDO_LIMIT: usize = 100;

/// A diagram editor that records each change as one undo step and keeps the file
/// dirty until [`Editor::mark_saved`].
#[derive(Debug, Clone)]
pub struct Editor {
    file: File,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    dirty: bool,
    ids: Ids,
    /// Session-only layer selection for new cells; excluded from saves and undo,
    /// as in draw.io.
    current: Option<CellId>,
}

/// State restored by undo or redo: a page, the page list, or file attributes.
// ponytail: snapshots clone a whole page, fine at a few thousand cells for the hundred steps
// kept; command objects are the upgrade when memory or diffing matters.
#[derive(Debug, Clone)]
enum Snapshot {
    Page { index: usize, page: Page },
    Pages(Vec<Page>),
    FileAttrs(Vec<(String, String)>),
}

/// Draw.io cell IDs in `<guid>-<n>` form (`mxGraphModel.createId`).
#[derive(Debug, Clone)]
struct Ids {
    prefix: String,
    next: u64,
}

impl Ids {
    /// The next id that is not already on `page`.
    fn fresh(&mut self, page: &Page) -> CellId {
        loop {
            let id = format!("{}-{}", self.prefix, self.next);
            self.next += 1;
            if page.cell(&id).is_none() {
                return id;
            }
        }
    }
}

impl Editor {
    pub fn new(file: File) -> Editor {
        Editor {
            file,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            ids: Ids {
                prefix: guid(),
                next: 1,
            },
            current: None,
        }
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    /// Set a file-level attribute as one undo step.
    pub fn set_file_attr(&mut self, key: &str, value: &str) {
        let before = self.file.attrs.clone();
        set_attr(&mut self.file.attrs, key, value);
        if self.file.attrs != before {
            self.record(Snapshot::FileAttrs(before));
        }
    }

    /// Remove a file-level attribute as one undo step.
    pub fn clear_file_attr(&mut self, key: &str) {
        let before = self.file.attrs.clone();
        self.file.attrs.retain(|(k, _)| k != key);
        if self.file.attrs != before {
            self.record(Snapshot::FileAttrs(before));
        }
    }

    pub fn page(&self, i: usize) -> Result<&Page, Error> {
        self.file.page(i)
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Take back the last change; `false` when there is none.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        let back = self.swap(step);
        self.redo.push(back);
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        let back = self.swap(step);
        self.undo.push(back);
        self.dirty = true;
        true
    }

    /// A vertex at `rect` (absolute), inside `parent` or the layer new cells go into
    /// ([`Editor::set_current_layer`]).
    pub fn add_vertex(
        &mut self,
        page: usize,
        parent: Option<&str>,
        rect: Rect,
        style: &str,
        label: &str,
    ) -> Result<CellId, Error> {
        let current = self.current.clone();
        self.edit(page, |p, ids| {
            let into = match parent {
                Some(id) => id.to_string(),
                None => default_layer(p, current.as_deref())?,
            };
            let id = ids.fresh(p);
            add_vertex(p, &id, &into, rect, style, label)?;
            Ok(id)
        })
    }

    /// [`add_edge`] in the layer new cells go into, under a fresh id.
    pub fn add_edge(
        &mut self,
        page: usize,
        source: (Option<&str>, Point),
        target: (Option<&str>, Point),
        style: &str,
    ) -> Result<CellId, Error> {
        let current = self.current.clone();
        self.edit(page, |p, ids| {
            let layer = default_layer(p, current.as_deref())?;
            let id = ids.fresh(p);
            add_edge(p, &id, &layer, source, target, style)?;
            Ok(id)
        })
    }

    /// The layer [`Editor::add_vertex`] and [`Editor::add_edge`] put a new cell on page `page`
    /// into.
    pub fn insert_layer(&self, page: usize) -> Result<CellId, Error> {
        default_layer(self.file.page(page)?, self.current.as_deref())
    }

    /// [`move_cells`] on page `page`, drawn as `drawn`.
    pub fn move_cells(
        &mut self,
        page: usize,
        ids: &[CellId],
        dx: f64,
        dy: f64,
        drawn: &Scene,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| move_cells(p, ids, dx, dy, drawn))
    }

    /// [`set_end`] on page `page`.
    pub fn set_end(
        &mut self,
        page: usize,
        id: &str,
        source: bool,
        on: (Option<&str>, Point),
        constraint: Option<&Constraint>,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| set_end(p, id, source, on, constraint))
    }

    /// [`place_end`] on page `page`.
    pub fn place_end(
        &mut self,
        page: usize,
        id: &str,
        source: bool,
        at: Point,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| place_end(p, id, source, at))
    }

    /// [`move_label`] on page `page`.
    pub fn move_label(
        &mut self,
        page: usize,
        id: &str,
        route: &[Point],
        at: Point,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| move_label(p, id, route, at))
    }

    /// [`set_points`] on page `page`.
    pub fn set_points(&mut self, page: usize, id: &str, points: &[Point]) -> Result<(), Error> {
        self.edit(page, |p, _| set_points(p, id, points))
    }

    /// [`flip_edge`] on page `page`, as one step.
    pub fn flip_edge(&mut self, page: usize, id: &str) -> Result<(), Error> {
        self.edit(page, |p, _| flip_edge(p, id))
    }

    /// [`clear_points`] on page `page`.
    pub fn clear_points(&mut self, page: usize, ids: &[CellId]) -> Result<(), Error> {
        self.edit(page, |p, _| clear_points(p, ids))
    }

    /// [`resize`] on page `page`.
    pub fn resize(&mut self, page: usize, id: &str, rect: Rect, alone: bool) -> Result<(), Error> {
        self.edit(page, |p, _| resize(p, id, rect, alone))
    }

    /// [`turn_edge`] on page `page`.
    pub fn turn_edge(
        &mut self,
        page: usize,
        id: &str,
        centre: Point,
        degrees: f64,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| turn_edge(p, id, centre, degrees))
    }

    /// Set (or with `None` remove) one style key on every cell in `ids`, as one step.
    pub fn set_style(
        &mut self,
        page: usize,
        ids: &[CellId],
        key: &str,
        value: Option<&str>,
    ) -> Result<(), Error> {
        self.set_styles(page, ids, &[(key, value)])
    }

    /// [`set_styles`] on page `page`, as one step.
    pub fn set_styles(
        &mut self,
        page: usize,
        ids: &[CellId],
        pairs: &[(&str, Option<&str>)],
    ) -> Result<(), Error> {
        self.edit(page, |p, _| set_styles(p, ids, pairs))
    }

    /// [`set_style_flags`] on page `page`, as one step.
    pub fn set_style_flags(
        &mut self,
        page: usize,
        ids: &[CellId],
        key: &str,
        flags: u32,
        on: bool,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| set_style_flags(p, ids, key, flags, on))
    }

    /// [`flip`] on page `page`, as one step.
    pub fn flip(
        &mut self,
        page: usize,
        ids: &[CellId],
        horizontal: bool,
        drawn: &Scene,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| flip(p, ids, horizontal, drawn))
    }

    /// [`reverse`] on page `page`, as one step.
    pub fn reverse(&mut self, page: usize, ids: &[CellId], drawn: &Scene) -> Result<(), Error> {
        self.edit(page, |p, _| reverse(p, ids, drawn))
    }

    /// [`paste_style`] on page `page`, as one step.
    pub fn paste_style(&mut self, page: usize, ids: &[CellId], from: &Style) -> Result<(), Error> {
        self.edit(page, |p, _| paste_style(p, ids, from))
    }

    /// [`fix`] on page `page`, as one step.
    pub fn fix(&mut self, page: usize, ids: &[CellId], what: Fixed, on: bool) -> Result<(), Error> {
        self.edit(page, |p, _| fix(p, ids, what, on))
    }

    /// Replace a cell's whole style string.
    pub fn set_style_string(&mut self, page: usize, id: &str, style: &str) -> Result<(), Error> {
        self.edit(page, |p, _| {
            cell_mut(p, id)?.style = Style::parse(style);
            Ok(())
        })
    }

    /// Set a label from the editor's Markdown: stored as HTML with `html=1`.
    pub fn set_label_markdown(
        &mut self,
        page: usize,
        id: &str,
        markdown: &str,
    ) -> Result<(), Error> {
        let html = crate::label::markdown_to_html(markdown);
        self.edit(page, |p, _| {
            let cell = cell_mut(p, id)?;
            cell.set_label(&html);
            cell.style.set("html", Some("1"));
            Ok(())
        })
    }

    /// Remove cells, everything under them and every edge left without an end. The root and
    /// the layers are not removed this way.
    pub fn delete(&mut self, page: usize, ids: &[CellId]) -> Result<(), Error> {
        self.edit(page, |p, _| {
            check(p, ids)?;
            delete(p, ids);
            Ok(())
        })
    }

    /// Group at least two selected cells sharing the first cell's parent in document
    /// order (`mxGraph.groupCells`, `getCellsForGroup`). Insert a `group` in front of
    /// its siblings, sized to the selection bounds, preserving page positions
    /// (`getBoundsForGroup`). Returns the group id, or `None` if nothing can be grouped.
    // mxGraph.js 4043-4150; Graph.js 13290-13345 (bounds), 18879 (the group's style)
    pub fn group(&mut self, page: usize, ids: &[CellId]) -> Result<Option<CellId>, Error> {
        self.edit(page, |p, fresh| {
            check(p, ids)?;
            let chosen: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let ordered = p.cells.iter().filter(|c| chosen.contains(c.id.as_str()));
            let ordered: Vec<&Cell> = ordered.collect();
            let Some(parent) = ordered.first().and_then(|c| c.parent.clone()) else {
                return Ok(None);
            };
            let cells: Vec<CellId> = ordered
                .iter()
                .filter(|c| c.parent.as_ref() == Some(&parent))
                .map(|c| c.id.clone())
                .collect();
            let bounds = group_bounds(p, &cells);
            let (true, Some(bounds)) = (cells.len() > 1, bounds) else {
                return Ok(None);
            };
            let id = fresh.fresh(p);
            let mut group = Cell::new_vertex(&id, &parent, bounds, "group", "");
            group.attrs.push(("connectable".into(), "0".into()));
            let at = subtree_end(p, &parent);
            p.cells.insert(at, group);
            append_to(p, &cells, &id);
            for cell in &cells {
                shift(p, cell, -bounds.x, -bounds.y);
            }
            Ok(Some(id))
        })
    }

    /// [`ungroup`] on page `page`.
    pub fn ungroup(&mut self, page: usize, ids: &[CellId]) -> Result<Vec<CellId>, Error> {
        self.edit(page, |p, _| ungroup(p, ids))
    }

    /// Copies of cells and their subtrees, with `offset` a grid step of the page down and right,
    /// as draw.io's Duplicate puts them (`Graph.duplicateCells`), and otherwise on the originals,
    /// edges between copied cells reconnected to the copies. Returns the new top-level ids.
    pub fn duplicate(
        &mut self,
        page: usize,
        ids: &[CellId],
        offset: bool,
    ) -> Result<Vec<CellId>, Error> {
        self.edit(page, |p, new_ids| {
            check(p, ids)?;
            let top = topmost(p, ids);
            let copied = with_subtrees(p, top.iter().cloned());
            let copied = p.cells.iter().filter(|c| copied.contains(&c.id));
            let fresh = fresh_ids(p, new_ids, copied);
            // Each copy goes right after the last cell of its original's subtree.
            let mut blocks = Vec::new();
            for original in &top {
                let subtree = with_subtrees(p, [original.clone()]);
                let (mut end, mut block) = (0, Vec::new());
                for (i, cell) in p.cells.iter().enumerate() {
                    if subtree.contains(&cell.id) {
                        block.push(copy_of(cell, &fresh));
                        end = i + 1;
                    }
                }
                blocks.push((end, block));
            }
            // The last place first, so that inserting leaves the earlier places where they are.
            blocks.sort_by_key(|(end, _)| std::cmp::Reverse(*end));
            for (end, block) in blocks {
                p.cells.splice(end..end, block);
            }
            let copies: Vec<CellId> = top.iter().map(|id| fresh[id].clone()).collect();
            let step = p.grid_size();
            for copy in copies.iter().filter(|_| offset) {
                shift(p, copy, step, step);
            }
            Ok(copies)
        })
    }

    /// Paste clipboard pages as one undo step. Import the first onto `page`, into `group` where
    /// one is given ([`paste_into`]); append the rest with fresh ids and missing names filled in.
    /// Returns the cells pasted onto `page` for selection.
    // diagramly/EditorUi.js 11240-11330
    pub fn paste(
        &mut self,
        page: usize,
        group: Option<&str>,
        from: &[Page],
        dx: f64,
        dy: f64,
    ) -> Result<Vec<CellId>, Error> {
        let [first, rest @ ..] = from else {
            return Ok(Vec::new());
        };
        let current = self.current.clone();
        let current = current.as_deref();
        if rest.is_empty() {
            return self.edit(page, |p, ids| {
                paste_into(p, ids, current, group, first, dx, dy)
            });
        }
        self.file.page(page)?;
        let mut pages = self.file.pages.clone();
        let onto = &mut pages[page];
        let pasted = paste_into(onto, &mut self.ids, current, group, first, dx, dy)?;
        fit_groups(&self.file.pages[page], onto);
        for from in rest {
            let mut added = from.clone();
            added.set_id(&guid());
            if added.name().is_empty() {
                added.set_name(&page_name(&pages));
            }
            pages.push(added);
        }
        let before = std::mem::replace(&mut self.file.pages, pages);
        self.record(Snapshot::Pages(before));
        Ok(pasted)
    }

    /// [`remove`] on page `page`.
    pub fn remove(&mut self, page: usize, ids: &[CellId], drawn: &Scene) -> Result<(), Error> {
        self.edit(page, |p, _| remove(p, ids, drawn))
    }

    /// Move each cell, with everything under it, among its siblings: above or below all of
    /// them, or past one. Cells moved together keep their order and do not pass each other.
    pub fn reorder(&mut self, page: usize, ids: &[CellId], z: ZOrder) -> Result<(), Error> {
        self.edit(page, |p, _| {
            check(p, ids)?;
            let chosen: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let up = matches!(z, ZOrder::ToFront | ZOrder::Forward);
            let mut order: Vec<CellId> = p
                .cells
                .iter()
                .filter(|c| chosen.contains(c.id.as_str()))
                .map(|c| c.id.clone())
                .collect();
            // The cell nearest to where they go moves first.
            if up {
                order.reverse();
            }
            for id in order {
                let at = p.index_of(&id).expect("checked above");
                let parent = p.cells[at].parent.clone();
                // The siblings on the side it moves to, bottom first.
                let mut passed = p.cells.iter().enumerate().filter_map(|(i, c)| {
                    let side = if up { i > at } else { i < at };
                    let sibling = c.parent == parent && !chosen.contains(c.id.as_str());
                    (side && sibling).then(|| c.id.clone())
                });
                let past = match z {
                    ZOrder::ToFront | ZOrder::Backward => passed.next_back(),
                    ZOrder::ToBack | ZOrder::Forward => passed.next(),
                };
                let Some(past) = past else {
                    continue;
                };
                let block = with_subtrees(p, [id]);
                let (moving, rest): (Vec<Cell>, Vec<Cell>) = std::mem::take(&mut p.cells)
                    .into_iter()
                    .partition(|c| block.contains(&c.id));
                p.cells = rest;
                let to = if up {
                    let over = with_subtrees(p, [past]);
                    p.cells
                        .iter()
                        .rposition(|c| over.contains(&c.id))
                        .map_or(p.cells.len(), |i| i + 1)
                } else {
                    p.index_of(&past).unwrap_or(0)
                };
                p.cells.splice(to..to, moving);
            }
            Ok(())
        })
    }

    /// Set (or remove) a page attribute: `pageWidth`, `pageHeight`, `background`, `gridSize`.
    pub fn set_page_attr(
        &mut self,
        page: usize,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), Error> {
        self.edit(page, |p, _| {
            p.set_model_attr(key, value);
            Ok(())
        })
    }

    /// A blank page put in at index `at`, up to the page count, named as draw.io names a new
    /// one; returns `at`.
    pub fn insert_page(&mut self, at: usize) -> Result<usize, Error> {
        if at > self.file.pages.len() {
            return Err(Error::NoPage(at));
        }
        self.edit_pages(|pages| {
            let page = Page::blank(&page_name(pages), &guid());
            pages.insert(at, page);
        });
        Ok(at)
    }

    /// A copy of `page`, from this diagram or another, put in at index `at`, up to the page
    /// count; returns `at`.
    pub fn paste_page(&mut self, at: usize, page: &Page) -> Result<usize, Error> {
        if at > self.file.pages.len() {
            return Err(Error::NoPage(at));
        }
        self.edit_pages(|pages| pages.insert(at, page_copy(page)));
        Ok(at)
    }

    /// Move page `from` so that it is page `to` afterwards, as draw.io's `MovePage` does.
    pub fn move_page(&mut self, from: usize, to: usize) -> Result<(), Error> {
        let count = self.file.pages.len();
        if let Some(out) = [from, to].into_iter().find(|i| *i >= count) {
            return Err(Error::NoPage(out));
        }
        self.edit_pages(|pages| {
            let page = pages.remove(from);
            pages.insert(to, page);
        });
        Ok(())
    }

    pub fn rename_page(&mut self, page: usize, name: &str) -> Result<(), Error> {
        self.edit(page, |p, _| {
            p.set_name(name);
            Ok(())
        })
    }

    /// Make the page edits `change` makes, of the page list or of its pages, one undo step,
    /// all or none: one that fails takes back those before it.
    pub fn at_once<T>(
        &mut self,
        change: impl FnOnce(&mut Editor) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let before = self.file.pages.clone();
        let (undo, redo) = (
            std::mem::take(&mut self.undo),
            std::mem::take(&mut self.redo),
        );
        let dirty = self.dirty;
        let out = change(self);
        (self.undo, self.redo) = (undo, redo);
        match out.is_ok() && self.file.pages != before {
            true => self.record(Snapshot::Pages(before)),
            false => (self.file.pages, self.dirty) = (before, dirty),
        }
        out
    }

    /// Refused for the last page: a file always has one.
    pub fn delete_page(&mut self, page: usize) -> Result<(), Error> {
        self.file.page(page)?;
        if self.file.pages.len() == 1 {
            return Err(Error::Refused("a diagram keeps at least one page"));
        }
        self.edit_pages(|pages| pages.remove(page));
        Ok(())
    }

    /// Select a session-only layer for new cells. `None`, locked or hidden layers use
    /// [`Page::default_parent`]. The caller clears selection on page switches, matching
    /// draw.io's default-parent reset.
    pub fn set_current_layer(&mut self, id: Option<CellId>) {
        self.current = id;
    }

    /// The selected layer if it still belongs to `page`, otherwise the default;
    /// used to mark the Layers list.
    pub fn current_layer(&self, page: usize) -> Option<&str> {
        let p = self.file.page(page).ok()?;
        let layers = p.layers();
        let picked = self.current.as_deref();
        picked
            .filter(|id| layers.iter().any(|l| l.id == *id))
            .or_else(|| p.default_parent())
    }

    /// A layer on top of the others, named `name`, as draw.io's Add Layer makes one. Its id.
    pub fn add_layer(&mut self, page: usize, name: &str) -> Result<CellId, Error> {
        self.edit(page, |p, ids| {
            let root = p.root().ok_or(Error::Refused("the page has no root"))?;
            let root = root.id.clone();
            let id = ids.fresh(p);
            let mut layer = Cell::layer(&id, &root);
            layer.set_label(name);
            p.cells.push(layer);
            Ok(id)
        })
    }

    /// Rename layer `id`: its value, which draw.io's Layers dialog shows.
    pub fn rename_layer(&mut self, page: usize, id: &str, name: &str) -> Result<(), Error> {
        self.edit(page, |p, _| {
            cell_mut(p, id)?.set_label(name);
            Ok(())
        })
    }

    /// Show or hide cell `id`, a layer above all, as draw.io writes it: `visible="0"`, or no
    /// attribute at all.
    pub fn set_visible(&mut self, page: usize, id: &str, visible: bool) -> Result<(), Error> {
        self.edit(page, |p, _| {
            let attrs = &mut cell_mut(p, id)?.attrs;
            match visible {
                true => attrs.retain(|(k, _)| k != "visible"),
                false => set_attr(attrs, "visible", "0"),
            }
            Ok(())
        })
    }

    /// Delete layer `id` with everything on it and every edge left without an end, as one step.
    /// Refused for the page's last layer: a page always has one to draw on.
    pub fn delete_layer(&mut self, page: usize, id: &str) -> Result<(), Error> {
        self.edit(page, |p, _| {
            let layers = p.layers();
            if !layers.iter().any(|l| l.id == id) {
                return Err(Error::NoCell(id.to_string()));
            }
            if layers.len() == 1 {
                return Err(Error::Refused("a page keeps at least one layer"));
            }
            let gone = with_subtrees(p, [id.to_string()]);
            remove_with_edges(p, gone);
            Ok(())
        })
    }

    /// Apply `change` to a copy of the page; commit successful changes and retain the
    /// original as the undo step.
    fn edit<T>(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut Page, &mut Ids) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut page = self.file.page(index)?.clone();
        let out = change(&mut page, &mut self.ids)?;
        fit_groups(&self.file.pages[index], &mut page);
        if page != self.file.pages[index] {
            let before = std::mem::replace(&mut self.file.pages[index], page);
            self.record(Snapshot::Page {
                index,
                page: before,
            });
        }
        Ok(out)
    }

    /// The same for the page list, for changes that cannot fail.
    fn edit_pages<T>(&mut self, change: impl FnOnce(&mut Vec<Page>) -> T) -> T {
        let mut pages = self.file.pages.clone();
        let out = change(&mut pages);
        if pages != self.file.pages {
            let before = std::mem::replace(&mut self.file.pages, pages);
            self.record(Snapshot::Pages(before));
        }
        out
    }

    fn record(&mut self, before: Snapshot) {
        if self.undo.len() == UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
        self.dirty = true;
    }

    /// Put `step` in place and return what it replaced, which is the step back.
    fn swap(&mut self, step: Snapshot) -> Snapshot {
        match step {
            Snapshot::Page { index, page } => Snapshot::Page {
                index,
                page: std::mem::replace(&mut self.file.pages[index], page),
            },
            Snapshot::Pages(pages) => {
                Snapshot::Pages(std::mem::replace(&mut self.file.pages, pages))
            }
            Snapshot::FileAttrs(attrs) => {
                Snapshot::FileAttrs(std::mem::replace(&mut self.file.attrs, attrs))
            }
        }
    }
}

/// The first `Page-N` from the page count on that no page is called already.
// diagramly/Pages.js `EditorUi.prototype.createPageName`
fn page_name(pages: &[Page]) -> String {
    (pages.len() + 1..)
        .map(|n| format!("Page-{n}"))
        .find(|name| pages.iter().all(|p| p.name() != name))
        .expect("an unbounded range")
}

/// `page` as draw.io's Duplicate Page copies one, under a fresh page id, and every cell, the root
/// and the layers too, renumbered `<guid>-<n>` from 0 in the order draw.io writes them, its
/// parent, source and target following. It keeps its name where draw.io's calls it "Copy of" the
/// name, since a file may hold one name twice. draw.io also points the ids in a
/// `data:action/json` link at the copies, a link accent does not follow.
// diagramly/Pages.js 1460-1515 (`duplicatePage`), mxGraphModel.js 554-565 and 705-775
fn page_copy(page: &Page) -> Page {
    let prefix = guid();
    let cells = page.cells.iter().enumerate();
    let fresh = cells
        .map(|(n, c)| (c.id.clone(), format!("{prefix}-{n}")))
        .collect();
    let mut copy = page.clone();
    copy.cells = page.cells.iter().map(|c| copy_of(c, &fresh)).collect();
    copy.set_id(&guid());
    copy
}

/// Import a clipboard page with fresh cell ids (`importGraphModel`). A single
/// layer's cells go into the current insertion layer, or into `group` where there is one,
/// placed from its corner, translated by (`dx`, `dy`); a multi-layer page retains
/// its layers. Drop references to cells not pasted. Returns the cells pasted onto a layer or
/// into the group.
// Graph.js 17723-17810
fn paste_into(
    page: &mut Page,
    new_ids: &mut Ids,
    current: Option<&str>,
    group: Option<&str>,
    from: &Page,
    dx: f64,
    dy: f64,
) -> Result<Vec<CellId>, Error> {
    let root = from.root().map(|c| c.id.clone());
    let cells = from.cells.iter().filter(|c| c.parent.is_some());
    let fresh = fresh_ids(page, new_ids, cells.clone());
    let mut copies: Vec<Cell> = cells.map(|c| copy_of(c, &fresh)).collect();
    let pasted_ids: HashSet<&CellId> = fresh.values().collect();
    let known = |id: &Option<CellId>| id.as_ref().is_some_and(|id| pasted_ids.contains(id));
    for copy in &mut copies {
        if !known(&copy.source) {
            copy.source = None;
        }
        if !known(&copy.target) {
            copy.target = None;
        }
    }
    let layers: Vec<CellId> = from.layers().iter().map(|l| fresh[&l.id].clone()).collect();
    let pasted: Vec<CellId>;
    if let [layer] = layers.as_slice() {
        // A group's cells are placed from its corner, a layer's from the page's.
        let placed = group.and_then(|id| Some((id.to_string(), page.absolute_rect(id)?)));
        let (into, corner) = match placed {
            Some((id, r)) => (id, Point::new(r.x, r.y)),
            None => (default_layer(page, current)?, Point::default()),
        };
        copies.retain(|c| &c.id != layer);
        for copy in &mut copies {
            if copy.parent.as_ref() == Some(layer) {
                copy.parent = Some(into.clone());
            }
        }
        pasted = copies
            .iter()
            .filter(|c| c.parent.as_ref() == Some(&into))
            .map(|c| c.id.clone())
            .collect();
        let at = subtree_end(page, &into);
        page.cells.splice(at..at, copies);
        for id in &pasted {
            shift(page, id, dx - corner.x, dy - corner.y);
        }
    } else {
        let into = page.root().map(|c| c.id.clone());
        for copy in copies.iter_mut().filter(|c| layers.contains(&c.id)) {
            copy.parent = into.clone().or(root.clone());
        }
        pasted = copies
            .iter()
            .filter(|c| c.parent.as_ref().is_some_and(|l| layers.contains(l)))
            .map(|c| c.id.clone())
            .collect();
        page.cells.extend(copies);
    }
    Ok(pasted)
}

/// Cut topmost selected cells and their descendants (`mxGraph.removeCells` without
/// edges). Retained edges disconnect at their drawn endpoints (`cellsRemoved`,
/// `disconnectTerminal`) so their geometry survives the cut.
// mxGraph.js 5037-5210
pub fn remove(p: &mut Page, ids: &[CellId], drawn: &Scene) -> Result<(), Error> {
    check(p, ids)?;
    let gone = with_subtrees(p, topmost(p, ids));
    let cut = |end: &Option<CellId>| end.as_ref().is_some_and(|id| gone.contains(id));
    let loose: Vec<CellId> = p
        .cells
        .iter()
        .filter(|c| !gone.contains(&c.id) && (cut(&c.source) || cut(&c.target)))
        .map(|c| c.id.clone())
        .collect();
    for id in loose {
        let origin = p.origin_of(&id);
        let route = drawn.route(&id).unwrap_or_default().to_vec();
        let Some(cell) = p.cell_mut(&id) else {
            continue;
        };
        let ends = [
            (cut(&cell.source), route.first()),
            (cut(&cell.target), route.last()),
        ];
        let g = cell.geometry.get_or_insert_with(|| Geometry {
            relative: true,
            ..Geometry::default()
        });
        for (i, (loose, at)) in ends.into_iter().enumerate() {
            let at = at.map(|a| Point::new(a.x - origin.x, a.y - origin.y));
            match (loose, i) {
                (false, _) => {}
                (true, 0) => {
                    g.source_point = at.or(g.source_point);
                    cell.source = None;
                }
                (true, _) => {
                    g.target_point = at.or(g.target_point);
                    cell.target = None;
                }
            }
        }
    }
    p.cells.retain(|c| !gone.contains(&c.id));
    Ok(())
}

/// Fresh ids for `cells`, none of them taken on `page`: what pasted and duplicated cells get.
fn fresh_ids<'a>(
    page: &Page,
    ids: &mut Ids,
    cells: impl IntoIterator<Item = &'a Cell>,
) -> HashMap<CellId, CellId> {
    cells
        .into_iter()
        .map(|c| (c.id.clone(), ids.fresh(page)))
        .collect()
}

/// `cell` under its fresh id, its parent, source and target following theirs where they have
/// one and kept where they do not.
fn copy_of(cell: &Cell, fresh: &HashMap<CellId, CellId>) -> Cell {
    let mut copy = cell.clone();
    copy.id = fresh[&cell.id].clone();
    for id in [&mut copy.parent, &mut copy.source, &mut copy.target] {
        if let Some(new) = id.as_ref().and_then(|old| fresh.get(old)) {
            *id = Some(new.clone());
        }
    }
    copy
}

/// Remove cells, everything under them and every edge left without an end. The root and the
/// layers are not removed this way.
fn delete(p: &mut Page, ids: &[CellId]) {
    let kept: HashSet<&str> = p
        .root()
        .into_iter()
        .chain(p.layers())
        .map(|c| c.id.as_str())
        .collect();
    let chosen = ids.iter().filter(|id| !kept.contains(id.as_str()));
    let gone = with_subtrees(p, chosen.cloned());
    remove_with_edges(p, gone);
}

/// Remove the cells in `gone` and every edge they leave without an end.
fn remove_with_edges(p: &mut Page, mut gone: HashSet<CellId>) {
    // An edge can end on another edge, so removing one can leave the next without an end.
    loop {
        let cut = |end: &Option<CellId>| end.as_ref().is_some_and(|id| gone.contains(id));
        let loose: Vec<CellId> = p
            .cells
            .iter()
            .filter(|c| !gone.contains(&c.id) && (cut(&c.source) || cut(&c.target)))
            .map(|c| c.id.clone())
            .collect();
        if loose.is_empty() {
            break;
        }
        gone = with_subtrees(p, gone.into_iter().chain(loose));
    }
    p.cells.retain(|c| !gone.contains(&c.id));
}

/// Reparent selected shapes' children without moving them, placing them in front
/// (`mxGraph.ungroupCells`). Remove emptied groups with no fill, stroke or image,
/// and their edges (`removeCellsAfterUngroup`); retained shapes cease to be containers.
/// Returns children followed by retained selections.
// mxGraph.js 4180-4290; Graph.js 20266; Actions.js 662-701
pub fn ungroup(p: &mut Page, ids: &[CellId]) -> Result<Vec<CellId>, Error> {
    check(p, ids)?;
    let groups: Vec<CellId> = ids
        .iter()
        .filter(|id| p.cell(id).is_some_and(|c| c.vertex) && p.children(id).next().is_some())
        .cloned()
        .collect();
    let mut chosen = Vec::new();
    for group in &groups {
        let Some(parent) = p.cell(group).and_then(|c| c.parent.clone()) else {
            continue;
        };
        let children: Vec<CellId> = p.children(group).map(|c| c.id.clone()).collect();
        // Kept where they are on the page: moved by the group's own place in its parent, a
        // child placed on the group by fractions of it placed from the new parent instead.
        let shift = p.absolute_rect(group).unwrap_or_default();
        let into = p.origin_of(group);
        let places: Vec<Option<Rect>> = children.iter().map(|c| p.absolute_rect(c)).collect();
        for (id, place) in children.iter().zip(places) {
            let relative = p
                .cell(id)
                .is_some_and(|c| c.vertex && c.geometry.as_ref().is_some_and(|g| g.relative));
            match place.filter(|_| relative) {
                Some(r) => {
                    if let Some(g) = p.cell_mut(id).and_then(|c| c.geometry.as_mut()) {
                        (g.x, g.y, g.relative) = (r.x - into.x, r.y - into.y, false);
                    }
                }
                None => self::shift(p, id, shift.x - into.x, shift.y - into.y),
            }
        }
        append_to(p, &children, &parent);
        chosen.extend(children);
    }
    let transparent: Vec<CellId> = groups
        .into_iter()
        .filter(|g| {
            p.cell(g).is_some_and(|c| {
                let style = c.style.resolve(false);
                let none = |key: &str| style.get(key).is_none_or(|v| v == "none");
                none("fillColor") && none("strokeColor") && style.get("image").is_none()
            })
        })
        .collect();
    delete(p, &transparent);
    for id in ids {
        let Some(cell) = p.cell(id) else { continue };
        if cell.vertex && p.children(id).next().is_none() {
            cell_mut(p, id)?.style.set("container", Some("0"));
        }
        chosen.push(id.clone());
    }
    Ok(chosen)
}

/// Where a cell added last under `parent` goes in the page's order: after everything under it.
fn subtree_end(p: &Page, parent: &str) -> usize {
    let inside = with_subtrees(p, [parent.to_string()]);
    p.cells
        .iter()
        .rposition(|c| inside.contains(&c.id))
        .map_or(p.cells.len(), |i| i + 1)
}

/// Append selected cells and their descendants under `parent` in document order,
/// in front of siblings (`mxGraphModel.add` at the child count).
fn append_to(p: &mut Page, ids: &[CellId], parent: &str) {
    let moving = with_subtrees(p, ids.iter().cloned());
    let (mut taken, rest): (Vec<Cell>, Vec<Cell>) = std::mem::take(&mut p.cells)
        .into_iter()
        .partition(|c| moving.contains(&c.id));
    p.cells = rest;
    for cell in taken.iter_mut().filter(|c| ids.contains(&c.id)) {
        cell.parent = Some(parent.to_string());
    }
    let at = subtree_end(p, parent);
    p.cells.splice(at..at, taken);
}

// The edits a drag previews, as functions of a page: the editor applies them to the page in
// the file as one undo step, and the canvas to a copy of it while the drag is under way.

/// Translate vertices, edge waypoints and endpoints by (`dx`, `dy`). Descendants
/// and edges between moved terminals follow; edge labels keep their relative position.
/// Disconnect moved edges from stationary terminals at endpoints from `drawn`,
/// matching mxGraph's `disconnectOnMove`.
pub fn move_cells(
    page: &mut Page,
    ids: &[CellId],
    dx: f64,
    dy: f64,
    drawn: &Scene,
) -> Result<(), Error> {
    start_move(page, ids, drawn)?.shift(page, dx, dy);
    Ok(())
}

/// Validate ids and disconnect edges from stationary terminals using `drawn`.
/// A drag prepares this once, then applies [`Moving::shift`] to a copy each frame
/// to avoid repeating preparation.
pub fn start_move(page: &mut Page, ids: &[CellId], drawn: &Scene) -> Result<Moving, Error> {
    check(page, ids)?;
    let top: HashSet<CellId> = topmost(page, ids).into_iter().collect();
    let moved = with_subtrees(page, top.iter().cloned());
    disconnect(page, &top, &moved, drawn);
    let moves = |end: &Option<CellId>| end.as_ref().is_some_and(|id| moved.contains(id));
    let between = page
        .cells
        .iter()
        .filter(|c| c.edge && !moved.contains(&c.id) && moves(&c.source) && moves(&c.target));
    let between: Vec<CellId> = between.map(|c| c.id.clone()).collect();
    let top = top.iter().flat_map(|id| moved_by(page, id));
    Ok(Moving {
        count: moved.len(),
        shifted: top.chain(between).collect(),
    })
}

/// A move [`start_move`] prepared.
#[derive(Debug, Clone)]
pub struct Moving {
    /// The cells whose geometry a move shifts: the topmost moved cells, and the edges between
    /// two of them.
    shifted: HashSet<CellId>,
    /// How many cells move, those inside the moved ones included.
    pub count: usize,
}

impl Moving {
    /// The second half of [`move_cells`]: shift the moved cells by (`dx`, `dy`).
    pub fn shift(&self, page: &mut Page, dx: f64, dy: f64) {
        for cell in &mut page.cells {
            if self.shifted.contains(&cell.id)
                && let Some(g) = &mut cell.geometry
            {
                translate(g, dx, dy);
            }
        }
    }
}

/// A vertex `id` at `rect` (absolute) inside `parent`.
pub fn add_vertex(
    page: &mut Page,
    id: &str,
    parent: &str,
    rect: Rect,
    style: &str,
    label: &str,
) -> Result<(), Error> {
    check(page, [parent])?;
    // A layer has no rectangle and places its children from the page origin.
    let origin = page.absolute_rect(parent).unwrap_or_default();
    let local = rect.translate(-origin.x, -origin.y);
    page.cells
        .push(Cell::new_vertex(id, parent, local, style, label));
    Ok(())
}

/// An edge `id` in `layer`. An end without a cell dangles at its point; an end with one keeps
/// the point too, as draw.io writes it.
pub fn add_edge(
    page: &mut Page,
    id: &str,
    layer: &str,
    source: (Option<&str>, Point),
    target: (Option<&str>, Point),
    style: &str,
) -> Result<(), Error> {
    check(page, [source.0, target.0].into_iter().flatten())?;
    page.cells
        .push(Cell::new_edge(id, layer, source, target, style));
    Ok(())
}

/// Give vertex `id` the absolute rectangle `rect`, what it holds scaled with it as draw.io's
/// handles and Arrange panel scale it ([`fit::scale_children`]), unless resized `alone`, as
/// draw.io's handles resize it with Alt (`mxVertexHandler.isRecursiveResize`).
pub fn resize(page: &mut Page, id: &str, rect: Rect, alone: bool) -> Result<(), Error> {
    check(page, [id])?;
    let was = page
        .absolute_rect(id)
        .ok_or(Error::Refused("only a shape can be resized"))?;
    let cell = page.cell(id).expect("checked above");
    if fit::is_transparent(cell) {
        return Err(Error::Refused(
            "a group sized by what it holds is not resized",
        ));
    }
    let scaled = !alone && fit::scales_children(page, cell);
    let origin = page.origin_of(id);
    if let Some(g) = page.cell_mut(id).and_then(|c| c.geometry.as_mut()) {
        (g.x, g.y) = (rect.x - origin.x, rect.y - origin.y);
        (g.width, g.height) = (rect.w, rect.h);
    }
    if scaled {
        let ratio = |new: f64, old: f64| if old != 0.0 { new / old } else { 1.0 };
        fit::scale_children(page, id, ratio(rect.w, was.w), ratio(rect.h, was.h));
    }
    Ok(())
}

/// Connect the source or target of edge `id` to shape `on.0`, pinned by `constraint`
/// or floating on its outline (`mxEdgeHandler.connect`). Without a shape, use the
/// absolute point `on.1` (`changeTerminalPoint`). Update the corresponding `exit`/
/// `entry` keys (`setConnectionConstraint`).
// mxGraph.setConnectionConstraint, mxGraph.js 7163-7213; mxEdgeHandler.js 1984-2046
pub fn set_end(
    page: &mut Page,
    id: &str,
    source: bool,
    (on, at): (Option<&str>, Point),
    constraint: Option<&Constraint>,
) -> Result<(), Error> {
    check(page, [id].into_iter().chain(on))?;
    let origin = page.origin_of(id);
    let cell = cell_mut(page, id)?;
    if !cell.edge {
        return Err(Error::Refused("only an edge has ends"));
    }
    let end = if source { "exit" } else { "entry" };
    for key in ["X", "Y", "Dx", "Dy", "Perimeter"] {
        cell.style.set(&format!("{end}{key}"), None);
    }
    if let Some(c) = constraint.filter(|_| on.is_some()) {
        let keys = [
            ("X", c.point.x),
            ("Y", c.point.y),
            ("Dx", c.dx),
            ("Dy", c.dy),
        ];
        for (key, n) in keys {
            cell.style.set(&format!("{end}{key}"), Some(&n.to_string()));
        }
        cell.style
            .set(&format!("{end}Perimeter"), (!c.perimeter).then_some("0"));
    }
    if on.is_none() {
        let g = cell.geometry.get_or_insert_with(|| Geometry {
            relative: true,
            ..Geometry::default()
        });
        let local = Some(Point::new(at.x - origin.x, at.y - origin.y));
        match source {
            true => g.source_point = local,
            false => g.target_point = local,
        }
    }
    let on = on.map(str::to_string);
    match source {
        true => cell.source = on,
        false => cell.target = on,
    }
    Ok(())
}

/// Put the free source (else target) end of edge `id` at `at`, in its parent as the file has
/// it, as draw.io's Arrange panel types a line's start and end and nothing else; an end on a
/// shape, or one with no point, has none to place.
// ArrangePanel.addEdgeGeometry, Format.js 3670-3812
pub fn place_end(page: &mut Page, id: &str, source: bool, at: Point) -> Result<(), Error> {
    let cell = cell_mut(page, id)?;
    let free = cell.edge
        && match source {
            true => cell.source.is_none(),
            false => cell.target.is_none(),
        };
    let point = cell.geometry.as_mut().and_then(|g| match source {
        true => g.source_point.as_mut(),
        false => g.target_point.as_mut(),
    });
    match point.filter(|_| free) {
        Some(point) => {
            *point = at;
            Ok(())
        }
        None => Err(Error::Refused(
            "only a line's free end has a point to place",
        )),
    }
}

/// Place edge `id`'s label at absolute point `at` along `route` (`mxEdgeHandler.moveLabel`).
/// Relative geometry stores the nearest position along/across the edge in `x`/`y`,
/// with the remainder as an offset; other geometry stores an offset from the endpoints'
/// midpoint.
// mxEdgeHandler.moveLabel, mxEdgeHandler.js 1924-1966
pub fn move_label(page: &mut Page, id: &str, route: &[Point], at: Point) -> Result<(), Error> {
    check(page, [id])?;
    let (Some(&first), Some(&last)) = (route.first(), route.last()) else {
        return Err(Error::Refused("the edge is not drawn"));
    };
    let cell = cell_mut(page, id)?;
    let Some(g) = cell.geometry.as_mut().filter(|_| cell.edge) else {
        return Err(Error::Refused("only an edge's label moves along it"));
    };
    if g.relative {
        let (x, y) = relative_point(route, at);
        g.x = (x * 10000.0).round() / 10000.0;
        g.y = y.round();
        g.offset = None;
        let on = crate::scene::edge_label_at(route, g);
        g.offset = Some(Point::new((at.x - on.x).round(), (at.y - on.y).round()));
    } else {
        let middle = Point::new((first.x + last.x) / 2.0, (first.y + last.y) / 2.0);
        g.offset = Some(Point::new(
            (at.x - middle.x).round(),
            (at.y - middle.y).round(),
        ));
        (g.x, g.y) = (0.0, 0.0);
    }
    Ok(())
}

/// Where along an edge routed through `points` the point nearest `p` is, from -1 at its start to
/// 1 at its end, and how far `p` is across it, negative on its left.
// mxGraphView.getRelativePoint, mxGraphView.js 2101-2193
fn relative_point(points: &[Point], p: Point) -> (f64, f64) {
    let segments: Vec<f64> = points.windows(2).map(|w| w[0].distance(w[1])).collect();
    let total: f64 = segments.iter().sum();
    // The segment nearest the point, the last of equals, and how far along the edge it starts.
    let (mut index, mut length, mut walked) = (0, 0.0, 0.0);
    let mut nearest = crate::geom::distance_to_segment(p, points[0], points[1]);
    for i in 2..points.len() {
        let d = crate::geom::distance_to_segment(p, points[i - 1], points[i]);
        walked += segments[i - 2];
        if d <= nearest {
            (nearest, index, length) = (d, i - 1, walked);
        }
    }
    let (p0, pe) = (points[index], points[index + 1]);
    let (sx, sy) = (p0.x - pe.x, p0.y - pe.y);
    let (px, py) = (sx - (p.x - pe.x), sy - (p.y - pe.y));
    let dot = px * sx + py * sy;
    let projected = match dot <= 0.0 {
        true => 0.0,
        false => (dot * dot / (sx * sx + sy * sy)).sqrt(),
    };
    let projected = projected.min(segments[index]);
    let mut across = crate::geom::distance_to_segment(p, p0, pe);
    if relative_ccw(p0, pe, p) == -1 {
        across = -across;
    }
    let along = match total > 0.0 {
        true => (total / 2.0 - length - projected) / total * -2.0,
        false => 0.0,
    };
    (along, across)
}

/// Turn edge `id`'s elbow the other way, horizontal (as it is without `elbow`) to vertical and
/// back, as draw.io's `Graph.flipEdge` does for a double click on an elbow's handle.
// Graph.js 18524-18535
pub fn flip_edge(page: &mut Page, id: &str) -> Result<(), Error> {
    let cell = cell_mut(page, id)?;
    if !cell.edge {
        return Err(Error::Refused("only an edge has an elbow"));
    }
    let flipped = match cell.style.resolve(true).get("elbow") {
        Some("horizontal") | None => "vertical",
        Some(_) => "horizontal",
    };
    cell.style.set("elbow", Some(flipped));
    Ok(())
}

/// Give edge `id` the waypoints `points`, absolute, none for an empty list
/// (`mxEdgeHandler.changePoints`).
pub fn set_points(page: &mut Page, id: &str, points: &[Point]) -> Result<(), Error> {
    check(page, [id])?;
    let origin = page.origin_of(id);
    let cell = cell_mut(page, id)?;
    if !cell.edge {
        return Err(Error::Refused("only an edge has waypoints"));
    }
    let local = points
        .iter()
        .map(|p| Point::new(p.x - origin.x, p.y - origin.y));
    let g = cell.geometry.get_or_insert_with(|| Geometry {
        relative: true,
        ..Geometry::default()
    });
    g.points = (!points.is_empty()).then(|| local.collect());
    Ok(())
}

/// Take the waypoints off the edges among `ids`, in them and on them or on what they hold, as
/// draw.io's Clear Waypoints does: each label goes back to the middle of its edge too, a loop kept
/// inside its shape goes back to its own routing, and a locked edge is left as it is.
// Actions.js 1701-1739 `clearWaypoints`, `mxGraph.addAllEdges`, `Graph.isCellLocked`
pub fn clear_points(page: &mut Page, ids: &[CellId]) -> Result<(), Error> {
    check(page, ids)?;
    let held = with_subtrees(page, ids.iter().cloned());
    let on = |end: &Option<CellId>| end.as_ref().is_some_and(|id| held.contains(id));
    let edges: Vec<CellId> = (page.cells.iter())
        .filter(|c| c.edge && (held.contains(&c.id) || on(&c.source) || on(&c.target)))
        .filter(|c| !locked(page, &c.id))
        .map(|c| c.id.clone())
        .collect();
    for id in edges {
        let cell = cell_mut(page, &id)?;
        if let Some(g) = cell.geometry.as_mut() {
            (g.points, g.offset) = (None, None);
            (g.x, g.y) = (0.0, 0.0);
        }
        cell.style.set("innerLoopWaypoints", None);
    }
    Ok(())
}

/// Those of `ids` draw.io lets be edited, which its Order commands move (`Graph.orderCells`,
/// `mxGraph.getEditableCells`): neither locked nor in anything locked, nor `editable=0`.
pub fn editable(page: &Page, ids: &[CellId]) -> Vec<CellId> {
    let editable = |id: &&CellId| {
        let cell = page.cell(id);
        cell.is_some_and(|c| c.style.get("editable") != Some("0")) && !locked(page, id)
    };
    ids.iter().filter(editable).cloned().collect()
}

/// Whether `id`, or anything it is in, is locked (`Graph.isCellLocked`).
fn locked(page: &Page, id: &str) -> bool {
    let mut at = page.cell(id);
    // As many steps as there are cells, which a `parent` loop in a broken file cannot outlast.
    for _ in 0..page.cells.len() {
        match at {
            Some(c) if c.is_locked() => return true,
            Some(c) => at = c.parent.as_deref().and_then(|p| page.cell(p)),
            None => return false,
        }
    }
    false
}

/// Turn edge `id` `degrees` clockwise about `centre` (absolute): its end points and waypoints,
/// as `mxGeometry.rotate` turns an edge's, since an edge has no `rotation` of its own. To a
/// hundredth, which keeps float dust out of the file; an end on a shape stays where it is.
pub fn turn_edge(page: &mut Page, id: &str, centre: Point, degrees: f64) -> Result<(), Error> {
    check(page, [id])?;
    let origin = page.origin_of(id);
    let cell = cell_mut(page, id)?;
    if !cell.edge {
        return Err(Error::Refused("only an edge turns by its points"));
    }
    let centre = Point::new(centre.x - origin.x, centre.y - origin.y);
    let hundredth = |v: f64| (v * 100.0).round() / 100.0;
    if let Some(g) = &mut cell.geometry {
        let waypoints = g.points.iter_mut().flatten();
        for p in waypoints
            .chain(&mut g.source_point)
            .chain(&mut g.target_point)
        {
            let turned = crate::geom::rotate(*p, centre, degrees);
            *p = Point::new(hundredth(turned.x), hundredth(turned.y));
        }
    }
    Ok(())
}

/// Set or remove style keys on every cell in `ids`, including keys controlling
/// connector routing. A picture's fill and line colours are its `imageBackground` and
/// `imageBorder`, the keys draw.io's Format panel writes for one.
// Format.js 6907, 7264
pub fn set_styles(
    page: &mut Page,
    ids: &[CellId],
    pairs: &[(&str, Option<&str>)],
) -> Result<(), Error> {
    for id in ids {
        let cell = cell_mut(page, id)?;
        let picture = cell.vertex && cell.style.resolve(false).shape() == "image";
        for (key, value) in pairs {
            let key = match (picture, *key) {
                (true, "fillColor") => "imageBackground",
                (true, "strokeColor") => "imageBorder",
                (_, key) => key,
            };
            cell.style.set(key, *value);
        }
    }
    Ok(())
}

/// Set (`on`) or clear the bits `flags` of the number `key` on each of `ids`, its other bits as
/// that cell has them, as mxGraph's `setCellStyleFlags` does for draw.io's Bold, Italic and
/// Underline.
pub fn set_style_flags(
    page: &mut Page,
    ids: &[CellId],
    key: &str,
    flags: u32,
    on: bool,
) -> Result<(), Error> {
    for id in ids {
        let cell = cell_mut(page, id)?;
        let bits = cell.style.resolve(cell.edge).num(key, 0.0) as u32;
        let bits = match on {
            true => bits | flags,
            false => bits & !flags,
        };
        cell.style.set(key, Some(&bits.to_string()));
    }
    Ok(())
}

/// What a shape's switch to a length of its own fixes, where it would grow with the shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixed {
    /// Its rounded corner, `arcSize`, with `absoluteArcSize=1` ([`Corner`](crate::shapes::Corner)).
    Corner,
    /// How far in its `size` reaches, with `fixedSize=1` ([`Inset`](crate::shapes::Inset)).
    Size,
}

/// Fix `what` on the shapes of `ids` that have it, or let it grow with them again, each with the
/// value that keeps it where it is drawn; the others, and shapes already so, are left as they
/// are.
pub fn fix(page: &mut Page, ids: &[CellId], what: Fixed, on: bool) -> Result<(), Error> {
    use crate::shapes::{Corner, Inset, Placement};
    for id in ids {
        let cell = cell_mut(page, id)?;
        let style = cell.style.resolve(false);
        let Some(g) = cell.geometry.as_ref().filter(|_| cell.vertex) else {
            continue;
        };
        let b = Placement::of(Rect::new(0.0, 0.0, g.width, g.height), &style).bounds;
        let (flag, key, kept) = match what {
            Fixed::Corner => match Corner::of(style.shape()) {
                Some(corner) => ("absoluteArcSize", "arcSize", corner.kept(b, &style, on)),
                None => continue,
            },
            Fixed::Size => match Inset::of(style.shape()) {
                Some(inset) => ("fixedSize", "size", inset.kept(b, &style, on)),
                None => continue,
            },
        };
        if style.flag(flag, false) == on {
            continue;
        }
        cell.style.set(flag, on.then_some("1"));
        if let Some(value) = kept {
            cell.style.set(key, Some(&value.to_string()));
        }
    }
    Ok(())
}

/// Mirror the topmost cells of `ids` across their middles, as draw.io's Flip does. A shape takes
/// `flipH` (or `flipV`) as the first of them did not have it, and `legacyAnchorPoints=0` so its
/// connection points follow; what is directly inside one is mirrored within it, a shape by its
/// box and an arrow by its waypoints and loose ends. An arrow's waypoints and loose ends are
/// mirrored across the middle of its route as `drawn` has it, at least a unit across
/// (`mxGraphView.updateEdgeBounds`); an arrow not drawn stays.
// Graph.flipCells, flipChildren, flipEdgePoints: Graph.js 22700-22790, 22960-23005
pub fn flip(page: &mut Page, ids: &[CellId], horizontal: bool, drawn: &Scene) -> Result<(), Error> {
    let top = topmost(page, ids);
    let of = |kind: fn(&Cell) -> bool| -> Vec<CellId> {
        let cells = top.iter().filter(|id| page.cell(id).is_some_and(kind));
        cells.cloned().collect()
    };
    let (edges, shapes) = (of(|c| c.edge), of(|c| c.vertex));
    for id in &edges {
        let along = |p: &Point| if horizontal { p.x } else { p.y };
        let route = drawn.route(id).unwrap_or_default().iter().map(along);
        let (low, high) = route.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
            (l.min(v), h.max(v))
        });
        if low.is_finite() {
            let middle = low + (high - low).max(1.0) / 2.0 - along(&page.origin_of(id));
            mirror(cell_mut(page, id)?, horizontal, middle);
        }
    }
    let key = if horizontal { "flipH" } else { "flipV" };
    let Some(first) = shapes.first().and_then(|id| page.cell(id)) else {
        return Ok(());
    };
    let on = !first.style.resolve(false).flag(key, false);
    for id in &shapes {
        let own = page.cell(id).and_then(|c| fit::own_box(page, c));
        let middle = own.map(|b| match horizontal {
            true => b.x + b.w / 2.0,
            false => b.y + b.h / 2.0,
        });
        if let Some(middle) = middle {
            // What a group sized by what it holds holds is mirrored, the group staying 0,0,0,0.
            let inside = page.children(id).flat_map(|c| moved_by(page, &c.id));
            let inside: Vec<CellId> = inside.collect();
            for child in &inside {
                mirror(cell_mut(page, child)?, horizontal, middle);
            }
        }
        let style = &mut cell_mut(page, id)?.style;
        style.set(key, on.then_some("1"));
        style.set("legacyAnchorPoints", Some("0"));
    }
    Ok(())
}

/// The style keys of an arrow's two ends, its start's first: where it meets its shape, how far
/// off it stays, the port it is on, the sides it may leave by and how far it runs out straight.
const END_KEYS: [(&str, &str); 9] = [
    ("exitX", "entryX"),
    ("exitY", "entryY"),
    ("exitDx", "entryDx"),
    ("exitDy", "entryDy"),
    ("exitPerimeter", "entryPerimeter"),
    ("sourcePerimeterSpacing", "targetPerimeterSpacing"),
    ("sourcePort", "targetPort"),
    ("sourcePortConstraint", "targetPortConstraint"),
    ("sourceJettySize", "targetJettySize"),
];

/// Turn each arrow of `ids` round, as draw.io's Turn does an edge (Reverse, `Ctrl+R`): its ends
/// swap, each with the keys of where it meets its shape ([`END_KEYS`]), and its waypoints run
/// the other way, so it keeps its route and its head points back along it. A loop routed round
/// its shape by its style first takes the bends `drawn` has for it as waypoints kept inside it
/// (`innerLoopWaypoints`), which then run the other way round, its ends met square from then on
/// as an orthogonal arrow's are. Shapes, and arrows that are locked or not resizable, stay as
/// they are.
// Graph.turnShapes, Graph.js 19669-19770, which swaps the exits, entries and perimeter spacings
// alone; the ports, port constraints and jetty sizes go with their ends here too.
pub fn reverse(page: &mut Page, ids: &[CellId], drawn: &Scene) -> Result<(), Error> {
    check(page, ids)?;
    let hundredth = |v: f64| (v * 100.0).round() / 100.0;
    for id in ids {
        let Some(cell) = page.cell(id) else { continue };
        let style = cell.style.resolve(true);
        if !cell.edge || style.get("resizable") == Some("0") || locked(page, id) {
            continue;
        }
        let route = drawn.route(id).unwrap_or_default();
        let unbent = (cell.geometry.as_ref())
            .is_some_and(|g| g.points.as_ref().is_none_or(|points| points.len() < 2));
        let looped = cell.source.is_some()
            && cell.source == cell.target
            && unbent
            && route.len() >= 4
            && style.get("exitX").is_none()
            && style.get("entryX").is_none();
        let origin = page.origin_of(id);
        let cell = cell_mut(page, id)?;
        if looped {
            let inner = route[1..route.len() - 1].iter();
            let at = |p: &Point| Point::new(hundredth(p.x - origin.x), hundredth(p.y - origin.y));
            if let Some(g) = cell.geometry.as_mut() {
                g.points = Some(inner.map(at).collect());
            }
            cell.style.set("edgeStyle", Some("orthogonalEdgeStyle"));
            cell.style.set("innerLoopWaypoints", Some("1"));
        }
        std::mem::swap(&mut cell.source, &mut cell.target);
        if let Some(g) = cell.geometry.as_mut() {
            g.points.iter_mut().for_each(|points| points.reverse());
            std::mem::swap(&mut g.source_point, &mut g.target_point);
        }
        for (start, end) in END_KEYS {
            let at_start = cell.style.get(start).map(str::to_string);
            let at_end = cell.style.get(end).map(str::to_string);
            cell.style.set(start, at_end.as_deref());
            cell.style.set(end, at_start.as_deref());
        }
    }
    Ok(())
}

/// Mirror `cell`'s place in its parent across `middle`: a shape's box, an arrow's waypoints and
/// loose ends. A box placed by fractions of its parent (`relative`), `middle` being the parent's,
/// keeps to fractions: the one from the other side, its offset taking its size. draw.io's own
/// `flipChildren` mirrors such a fraction as if it were units, throwing the box far off.
fn mirror(cell: &mut Cell, horizontal: bool, middle: f64) {
    let edge = cell.edge;
    let Some(g) = cell.geometry.as_mut() else {
        return;
    };
    let across = |v: &mut f64, size: f64| *v = 2.0 * middle - *v - size;
    if edge {
        let points = g.points.iter_mut().flatten();
        for p in points
            .chain(g.source_point.as_mut())
            .chain(g.target_point.as_mut())
        {
            across(if horizontal { &mut p.x } else { &mut p.y }, 0.0);
        }
    } else if g.relative {
        let o = g.offset.get_or_insert_default();
        match horizontal {
            true => (g.x, o.x) = (1.0 - g.x, 0.0 - o.x - g.width),
            false => (g.y, o.y) = (1.0 - g.y, 0.0 - o.y - g.height),
        }
    } else {
        match horizontal {
            true => across(&mut g.x, g.width),
            false => across(&mut g.y, g.height),
        }
    }
}

/// Apply draw.io's Paste Style while preserving shapes (`Graph.pasteCellStyles`,
/// forced). Text cells take only text keys; edge keys apply only to edges. Remove
/// keys absent from `from`, or set them to `none` when defaults would restore them.
// Graph.js 8404-8540; diagramly/Menus.js 910-917
pub fn paste_style(page: &mut Page, ids: &[CellId], from: &Style) -> Result<(), Error> {
    for id in ids {
        let cell = cell_mut(page, id)?;
        let (want, have) = (from.resolve(cell.edge), cell.style.resolve(cell.edge));
        let keys = match (cell.style.names("text"), cell.edge) {
            (true, _) => TEXT_LOOK.iter().collect::<Vec<_>>(),
            (false, false) => LOOK.iter().chain(TEXT_LOOK).collect(),
            (false, true) => LOOK.iter().chain(TEXT_LOOK).chain(EDGE_LOOK).collect(),
        };
        for &key in keys {
            match (want.get(key), have.get(key)) {
                (w, h) if w == h => {}
                (Some(w), _) => cell.style.set(key, Some(w)),
                (None, _) => {
                    cell.style.set(key, None);
                    if cell.style.resolve(cell.edge).get(key).is_some() {
                        cell.style.set(key, Some("none"));
                    }
                }
            }
        }
    }
    Ok(())
}

/// `NoCell` for the first of `ids` that is not on `page`.
fn check<S: AsRef<str>>(page: &Page, ids: impl IntoIterator<Item = S>) -> Result<(), Error> {
    for id in ids {
        let id = id.as_ref();
        if page.cell(id).is_none() {
            return Err(Error::NoCell(id.to_string()));
        }
    }
    Ok(())
}

fn cell_mut<'a>(page: &'a mut Page, id: &str) -> Result<&'a mut Cell, Error> {
    page.cell_mut(id)
        .ok_or_else(|| Error::NoCell(id.to_string()))
}

/// The layer new cells go into: `current` while it is a layer of `page` neither locked nor
/// hidden, [`Page::default_parent`] otherwise; refused when there is none.
fn default_layer(page: &Page, current: Option<&str>) -> Result<CellId, Error> {
    let layers = page.layers();
    let picked = layers
        .iter()
        .find(|l| Some(l.id.as_str()) == current && l.is_visible() && !l.is_locked());
    match picked
        .map(|l| l.id.as_str())
        .or_else(|| page.default_parent())
    {
        Some(id) => Ok(id.to_string()),
        None if layers.is_empty() => Err(Error::Refused("the page has no layer")),
        None => Err(Error::Refused(
            "every layer on this page is locked or hidden",
        )),
    }
}

/// Collect roots and descendants. Parent-first document order needs one pass;
/// repeat to handle other cell orders.
pub(crate) fn with_subtrees(
    page: &Page,
    roots: impl IntoIterator<Item = CellId>,
) -> HashSet<CellId> {
    let mut set: HashSet<CellId> = roots.into_iter().collect();
    loop {
        let size = set.len();
        for cell in &page.cells {
            if !set.contains(&cell.id) && cell.parent.as_ref().is_some_and(|p| set.contains(p)) {
                set.insert(cell.id.clone());
            }
        }
        if set.len() == size {
            return set;
        }
    }
}

/// The cells of `ids` that are not inside another of them, in document order.
pub(crate) fn topmost(page: &Page, ids: &[CellId]) -> Vec<CellId> {
    let chosen: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let children = page
        .cells
        .iter()
        .filter(|c| c.parent.as_deref().is_some_and(|p| chosen.contains(p)));
    let inner = with_subtrees(page, children.map(|c| c.id.clone()));
    page.cells
        .iter()
        .filter(|c| chosen.contains(c.id.as_str()) && !inner.contains(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

/// Disconnect moved edges from terminals absent from `moved`, using `drawn`
/// endpoints so translation preserves their positions. Keep `exit`/`entry` keys
/// as draw.io does.
// mxGraph.disconnectGraph, mxGraph.js 7459-7535; mxGraph.disconnectOnMove, 1557
fn disconnect(page: &mut Page, top: &HashSet<CellId>, moved: &HashSet<CellId>, drawn: &Scene) {
    let stays = |end: &Option<CellId>| end.as_ref().is_some_and(|id| !moved.contains(id));
    let edges: Vec<CellId> = page
        .cells
        .iter()
        .filter(|c| c.edge && top.contains(&c.id) && (stays(&c.source) || stays(&c.target)))
        .map(|c| c.id.clone())
        .collect();
    if edges.is_empty() {
        return;
    }
    for id in edges {
        // An edge not drawn (on a hidden layer) has no end to keep.
        let Some(route) = drawn.route(&id).filter(|p| p.len() >= 2) else {
            continue;
        };
        let origin = page.origin_of(&id);
        let local = |p: Point| Some(Point::new(p.x - origin.x, p.y - origin.y));
        let Some(cell) = page.cell_mut(&id) else {
            continue;
        };
        let (from, to) = (stays(&cell.source), stays(&cell.target));
        let g = cell.geometry.get_or_insert_with(|| Geometry {
            relative: true,
            ..Geometry::default()
        });
        if from {
            g.source_point = local(route[0]);
        }
        if to {
            g.target_point = local(route[route.len() - 1]);
        }
        if from {
            cell.source = None;
        }
        if to {
            cell.target = None;
        }
    }
}

/// Move a geometry as `mxGeometry.translate` does: a vertex's position, an edge's end points
/// and waypoints. A relative geometry, a label on an edge, keeps its place along the edge.
fn translate(g: &mut Geometry, dx: f64, dy: f64) {
    if !g.relative {
        g.x += dx;
        g.y += dy;
    }
    let waypoints = g.points.iter_mut().flatten();
    for p in waypoints
        .chain(&mut g.source_point)
        .chain(&mut g.target_point)
    {
        p.x += dx;
        p.y += dy;
    }
}

#[cfg(test)]
mod tests;
