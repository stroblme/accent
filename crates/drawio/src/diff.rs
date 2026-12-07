//! What changed between two revisions of a diagram: its pages paired, and each pair's shapes and
//! arrows told apart as added, removed or changed, for the comparison's drawing.
//!
//! Pages pair by id, as draw.io's `diffPages` pairs them (DiffSync.js 871-991), and what is left by
//! a name unique on both sides, then the last page left on each. Cells pair by id, and cells the
//! file gave no id or a taken one, which get a fresh one each time they are read, by being equal in
//! everything else. A cell's changes are its own: each is stored relative to its parent and joined
//! to its ends, so a shape moved by its group moving, or an arrow re-routed by a shape it joins
//! moving, is unchanged.

use std::collections::{HashMap, VecDeque};

use crate::model::{Cell, CellId, File, Geometry, Page, Value, attr};
use crate::style::{Color, parse_num};

/// The pages of two revisions, in the new file's order, removed pages last.
#[derive(Debug, Default, PartialEq)]
pub struct Diff {
    pub pages: Vec<PageDiff>,
}

/// One page of either revision, or the two revisions of one page.
#[derive(Debug, Default, PartialEq)]
pub struct PageDiff {
    /// The page's index in the old file, `None` for a page added.
    pub old: Option<usize>,
    /// The page's index in the new file, `None` for a page removed.
    pub new: Option<usize>,
    pub renamed: bool,
    /// Its size, page view, background, scale, shadow, maths or fonts changed: the view state
    /// draw.io diffs (`viewStateProperties`, DiffSync.js 34-36), its fold switch left out.
    pub settings: bool,
    /// A layer was added, removed, renamed, hidden, locked or moved: what the page holds that is
    /// not drawn.
    pub layers: bool,
    /// The shapes and arrows that changed, in the new page's order, removed ones last.
    pub cells: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub id: CellId,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Added,
    Removed,
    Changed(Aspects),
}

/// What about a changed cell changed; at least one is set.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Aspects {
    /// Moved or resized, or an arrow's waypoints or loose ends moved.
    pub geometry: bool,
    /// Drawn otherwise: what its style resolves to differs, not only how it is written.
    pub style: bool,
    pub label: bool,
    /// A user object's other attributes.
    pub data: bool,
    /// Put into or out of a group, or onto another layer.
    pub parent: bool,
    /// An arrow joined to another shape.
    pub ends: bool,
    /// Brought forward or sent back past its siblings.
    pub order: bool,
    /// Anything else the file keeps of it.
    pub other: bool,
}

impl PageDiff {
    /// How many shapes and arrows were added, removed and changed.
    pub fn counts(&self) -> (usize, usize, usize) {
        let count = |kind: fn(&Kind) -> bool| self.cells.iter().filter(|c| kind(&c.kind)).count();
        (
            count(|k| *k == Kind::Added),
            count(|k| *k == Kind::Removed),
            count(|k| matches!(k, Kind::Changed(_))),
        )
    }

    /// A cell added, removed or changed, which off the drawing is a layer's change.
    fn add(&mut self, cell: &Cell, kind: Kind) {
        match drawn(cell) {
            true => self.cells.push(Change {
                id: cell.id.clone(),
                kind,
            }),
            false => self.layers = true,
        }
    }
}

/// The changes from `old` to `new`. A side that is not there, a file added or deleted, is
/// `File::default()`, which has no page: `File::from_bytes("")` makes a blank one.
pub fn diff(old: &File, new: &File) -> Diff {
    let of_new = pair_pages(&old.pages, &new.pages);
    let mut pages: Vec<PageDiff> = of_new
        .iter()
        .enumerate()
        .map(|(j, i)| {
            let page = &new.pages[j];
            match *i {
                Some(i) => PageDiff {
                    old: Some(i),
                    new: Some(j),
                    ..page_diff(&old.pages[i], page)
                },
                None => PageDiff {
                    new: Some(j),
                    ..alone(page, Kind::Added)
                },
            }
        })
        .collect();
    let removed = (0..old.pages.len()).filter(|i| !of_new.contains(&Some(*i)));
    pages.extend(removed.map(|i| PageDiff {
        old: Some(i),
        ..alone(&old.pages[i], Kind::Removed)
    }));
    Diff { pages }
}

/// Which old page each new page is: by an id, then by a name, each found once on both sides
/// among the pages left, and then the last page left on each side. The third step pairs a bare
/// `<mxGraphModel>`, which is given a fresh page id each time it is read.
fn pair_pages(old: &[Page], new: &[Page]) -> Vec<Option<usize>> {
    let mut of_new = vec![None; new.len()];
    let keys: [fn(&Page) -> Option<&str>; 2] = [
        |p| attr(&p.attrs, "id").filter(|id| !id.is_empty()),
        |p| Some(p.name()).filter(|name| !name.is_empty()),
    ];
    for key in keys {
        let left_old: Vec<usize> = (0..old.len())
            .filter(|i| !of_new.contains(&Some(*i)))
            .collect();
        let left_new: Vec<usize> = (0..new.len()).filter(|&j| of_new[j].is_none()).collect();
        let only = |pages: &[Page], left: &[usize], k: &str| {
            let mut found = left.iter().filter(|&&i| key(&pages[i]) == Some(k));
            match (found.next(), found.next()) {
                (Some(&i), None) => Some(i),
                _ => None,
            }
        };
        for &j in &left_new {
            if let Some(k) = key(&new[j])
                && only(new, &left_new, k).is_some()
            {
                of_new[j] = only(old, &left_old, k);
            }
        }
    }
    let left_old: Vec<usize> = (0..old.len())
        .filter(|i| !of_new.contains(&Some(*i)))
        .collect();
    let left_new: Vec<usize> = (0..new.len()).filter(|&j| of_new[j].is_none()).collect();
    if let ([i], [j]) = (left_old.as_slice(), left_new.as_slice()) {
        of_new[*j] = Some(*i);
    }
    of_new
}

/// A page on one side only: every shape and arrow on it is `kind`.
fn alone(page: &Page, kind: Kind) -> PageDiff {
    let cells = page.cells.iter().filter(|c| drawn(c));
    PageDiff {
        cells: cells
            .map(|c| Change {
                id: c.id.clone(),
                kind,
            })
            .collect(),
        ..PageDiff::default()
    }
}

/// A shape or an arrow, not the root or a layer.
fn drawn(c: &Cell) -> bool {
    c.vertex || c.edge
}

fn page_diff(old: &Page, new: &Page) -> PageDiff {
    let mut out = PageDiff {
        renamed: old.name() != new.name(),
        settings: settings(old) != settings(new),
        ..PageDiff::default()
    };
    let at_old: HashMap<&str, usize> = old
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    // What each new cell is in the old page, by id.
    let by_id: Vec<Option<usize>> = new
        .cells
        .iter()
        .map(|c| at_old.get(c.id.as_str()).copied())
        .collect();
    let mut paired = vec![false; old.cells.len()];
    for i in by_id.iter().flatten() {
        paired[*i] = true;
    }
    // Cells left on both sides that are one cell under two ids: the same but for the id.
    let mut same = vec![false; new.cells.len()];
    let left: Vec<usize> = (0..old.cells.len()).filter(|i| !paired[*i]).collect();
    if !left.is_empty() {
        let mut held: HashMap<String, VecDeque<usize>> = HashMap::new();
        for i in left {
            held.entry(but_id(&old.cells[i])).or_default().push_back(i);
        }
        for (j, c) in new.cells.iter().enumerate() {
            if by_id[j].is_none()
                && let Some(i) = held.get_mut(&but_id(c)).and_then(VecDeque::pop_front)
            {
                paired[i] = true;
                same[j] = true;
            }
        }
    }
    let moved = reordered(old, new, &by_id);
    for (j, b) in new.cells.iter().enumerate() {
        let kind = match by_id[j] {
            _ if same[j] => continue,
            None => Kind::Added,
            Some(i) => {
                let a = &old.cells[i];
                let aspects = Aspects {
                    order: moved[j],
                    ..aspects(old, new, a, b)
                };
                if aspects == Aspects::default() {
                    continue;
                }
                Kind::Changed(aspects)
            }
        };
        out.add(b, kind);
    }
    for (i, a) in old.cells.iter().enumerate() {
        if !paired[i] {
            out.add(a, Kind::Removed);
        }
    }
    out
}

/// The page's view state draw.io diffs, each as it reads when the file leaves it out, so a save
/// that writes a default out or leaves it is no change.
fn settings(p: &Page) -> ((f64, f64), bool, Option<Color>, f64, [&str; 5]) {
    let or = |key, default| p.model_attr(key).unwrap_or(default);
    let scale = p.model_attr("pageScale").and_then(parse_num).unwrap_or(1.0);
    let rest = [
        or("backgroundImage", ""),
        or("shadow", "0"),
        or("math", "0"),
        or("extFonts", ""),
        or("adaptiveColors", ""),
    ];
    (p.size(), p.page_view(), p.background(), scale, rest)
}

/// A cell written out without its id, which cells paired by everything else share.
fn but_id(c: &Cell) -> String {
    format!(
        "{:?}",
        Cell {
            id: CellId::new(),
            ..c.clone()
        }
    )
}

/// What changed about cell `a` of page `old`, which is `b` of page `new`, its order aside.
fn aspects(old: &Page, new: &Page, a: &Cell, b: &Cell) -> Aspects {
    Aspects {
        parent: a.parent != b.parent,
        ends: a.source != b.source || a.target != b.target,
        label: a.label() != b.label(),
        data: data(&a.value) != data(&b.value),
        geometry: moved(old, new, a, b),
        // Written otherwise, such as with its keys in another order, is not drawn otherwise.
        style: a.style != b.style && a.style.resolve(a.edge) != b.style.resolve(b.edge),
        other: a.vertex != b.vertex || a.edge != b.edge || a.attrs != b.attrs || a.extra != b.extra,
        order: false,
    }
}

/// A user object's tag and its attributes but the label.
fn data(v: &Value) -> Option<(&str, Vec<&(String, String)>)> {
    match v {
        Value::Text(_) => None,
        Value::Object { tag, attrs } => Some((
            tag.as_str(),
            attrs.iter().filter(|(k, _)| k != "label").collect(),
        )),
    }
}

/// Whether cell `a` moved or changed size by itself. An arrow's end joined to a shape is drawn
/// from the shape, so the point kept for it is not compared: draw.io moves that point along with
/// an arrow moved with its shapes (`mxGeometry.translate`). A shape put under another parent is
/// compared where it is on the page, as its stored place is now from that parent.
fn moved(old: &Page, new: &Page, a: &Cell, b: &Cell) -> bool {
    if a.geometry == b.geometry {
        return false;
    }
    let (mut ga, mut gb) = (own(a), own(b));
    if a.parent != b.parent
        && let (Some(ra), Some(rb)) = (old.absolute_rect(&a.id), new.absolute_rect(&b.id))
    {
        if ra != rb {
            return true;
        }
        (ga.x, ga.y, gb.x, gb.y) = (0.0, 0.0, 0.0, 0.0);
    }
    ga != gb
}

/// The geometry a cell is drawn by: without the points kept for an arrow's joined ends, and an
/// empty list of waypoints the same as none.
fn own(c: &Cell) -> Geometry {
    let mut g = c.geometry.clone().unwrap_or_default();
    if c.source.is_some() {
        g.source_point = None;
    }
    if c.target.is_some() {
        g.target_point = None;
    }
    if g.points.as_ref().is_some_and(Vec::is_empty) {
        g.points = None;
    }
    g
}

/// Which new cells changed places among their siblings: of the cells with the same parent on
/// both sides, those off one longest run that kept its old order, as draw.io marks a cell whose
/// `previous` sibling changed (DiffSync.js 1047-1053) but without marking the ones it passed.
fn reordered(old: &Page, new: &Page, by_id: &[Option<usize>]) -> Vec<bool> {
    let mut siblings: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, b) in new.cells.iter().enumerate() {
        if let Some(i) = by_id[j]
            && let Some(parent) = b.parent.as_deref()
            && old.cells[i].parent.as_deref() == Some(parent)
        {
            siblings.entry(parent).or_default().push(j);
        }
    }
    let mut moved = vec![false; new.cells.len()];
    for js in siblings.values() {
        let was: Vec<usize> = js.iter().filter_map(|&j| by_id[j]).collect();
        for (k, kept) in kept_order(&was).into_iter().enumerate() {
            moved[js[k]] = !kept;
        }
    }
    moved
}

/// Which of `seq` lie on one longest increasing run through it (patience sorting, O(n log n)).
fn kept_order(seq: &[usize]) -> Vec<bool> {
    // The index of the smallest last value of a run of each length, and each value's predecessor.
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; seq.len()];
    for (k, &v) in seq.iter().enumerate() {
        let at = tails.partition_point(|&t| seq[t] < v);
        before[k] = at.checked_sub(1).map(|p| tails[p]);
        match tails.get_mut(at) {
            Some(t) => *t = k,
            None => tails.push(k),
        }
    }
    let mut kept = vec![false; seq.len()];
    let mut at = tails.last().copied();
    while let Some(k) = at {
        kept[k] = true;
        at = before[k];
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of `(id, name, cells)` pages, each holding the root `0` and the layer `1`.
    fn file(pages: &[(&str, &str, &str)]) -> File {
        let pages: String = pages
            .iter()
            .map(|(id, name, cells)| {
                format!(
                    r#"<diagram id="{id}" name="{name}"><mxGraphModel><root>
                    <mxCell id="0"/><mxCell id="1" parent="0"/>{cells}</root></mxGraphModel></diagram>"#
                )
            })
            .collect();
        File::from_bytes(format!("<mxfile>{pages}</mxfile>").as_bytes()).unwrap()
    }

    fn page(cells: &str) -> File {
        file(&[("p", "Page-1", cells)])
    }

    /// A shape under the layer.
    fn shape(id: &str, x: u32, label: &str, style: &str) -> String {
        format!(
            r#"<mxCell id="{id}" value="{label}" style="{style}" parent="1" vertex="1">
            <mxGeometry x="{x}" y="10" width="40" height="30" as="geometry"/></mxCell>"#
        )
    }

    /// The first page's changes are `expected`.
    fn changes(old: &File, new: &File, expected: &[(&str, Kind)]) {
        let d = diff(old, new);
        let cells = d.pages[0].cells.iter();
        let found: Vec<(&str, Kind)> = cells.map(|c| (c.id.as_str(), c.kind)).collect();
        assert_eq!(found, expected);
    }

    fn changed(f: impl Fn(&mut Aspects)) -> Kind {
        let mut a = Aspects::default();
        f(&mut a);
        Kind::Changed(a)
    }

    #[test]
    fn the_same_drawing_saved_again_has_no_changes() {
        let at = |stamp: &str, dx: u32, style: &str, math: &str| {
            let cells = shape("a", 10, "A", style);
            let xml = format!(
                r#"<mxfile modified="{stamp}" etag="{stamp}"><diagram id="p" name="P">
                <mxGraphModel dx="{dx}" {math}><root><mxCell id="0"/><mxCell id="1" parent="0"/>
                {cells}</root></mxGraphModel></diagram></mxfile>"#
            );
            File::from_bytes(xml.as_bytes()).unwrap()
        };
        // Stamped and scrolled otherwise, its style's keys in another order and the default maths
        // written out.
        let old = at("2026-01-01", 100, "rounded=1;whiteSpace=wrap;", "");
        let new = at("2026-02-02", 7, "whiteSpace=wrap;rounded=1;", r#"math="0""#);
        let d = diff(&old, &new);
        assert_eq!(d.pages.len(), 1);
        let p = &d.pages[0];
        assert_eq!((p.old, p.new), (Some(0), Some(0)));
        assert_eq!((p.renamed, p.settings, p.layers), (false, false, false));
        assert!(p.cells.is_empty(), "{:?}", p.cells);
    }

    #[test]
    fn a_shape_added_removed_moved_relabelled_and_restyled_is_told_apart() {
        let old = page(
            &[
                shape("a", 10, "A", ""),
                shape("b", 60, "B", ""),
                shape("c", 110, "C", ""),
                shape("d", 160, "D", ""),
            ]
            .concat(),
        );
        let mut new = page(
            &[
                shape("a", 20, "A", ""),
                shape("b", 60, "Bee", ""),
                shape("c", 110, "C", "fillColor=#ff0000;"),
                shape("e", 210, "E", ""),
            ]
            .concat(),
        );
        new.pages[0].cells[1].set_label("Ink");
        new.pages[0].set_model_attr("background", Some("#ffeeee"));
        changes(
            &old,
            &new,
            &[
                ("a", changed(|x| x.geometry = true)),
                ("b", changed(|x| x.label = true)),
                ("c", changed(|x| x.style = true)),
                ("e", Kind::Added),
                ("d", Kind::Removed),
            ],
        );
        let d = diff(&old, &new);
        assert!(d.pages[0].layers && d.pages[0].settings);
        assert_eq!(d.pages[0].counts(), (1, 1, 3));
    }

    #[test]
    fn an_edge_given_another_end_changes_its_ends_and_one_whose_shape_moved_does_not() {
        let edge = |id: &str, target: &str, at: u32| {
            format!(
                r#"<mxCell id="{id}" parent="1" source="a" target="{target}" edge="1">
                <mxGeometry relative="1" as="geometry">
                <mxPoint x="{at}" y="25" as="sourcePoint"/><mxPoint x="300" y="25" as="targetPoint"/>
                </mxGeometry></mxCell>"#
            )
        };
        let shapes = |a: u32| {
            [
                shape("a", a, "", ""),
                shape("b", 100, "", ""),
                shape("c", 200, "", ""),
            ]
            .concat()
        };
        // `a` moved, `e1` joined to `c` instead of `b`, and `e2`, still joined to `a`, keeps the
        // point draw.io moved along with it.
        let old = page(&[shapes(10), edge("e1", "b", 50), edge("e2", "c", 50)].concat());
        let new = page(&[shapes(30), edge("e1", "c", 50), edge("e2", "c", 70)].concat());
        changes(
            &old,
            &new,
            &[
                ("a", changed(|x| x.geometry = true)),
                ("e1", changed(|x| x.ends = true)),
            ],
        );
    }

    #[test]
    fn a_shape_put_into_a_group_changes_parent_and_a_moved_groups_shapes_do_not() {
        let cell = |id: &str, parent: &str, x: u32, y: u32, style: &str| {
            format!(
                r#"<mxCell id="{id}" style="{style}" parent="{parent}" vertex="1">
                <mxGeometry x="{x}" y="{y}" width="40" height="30" as="geometry"/></mxCell>"#
            )
        };
        let old = page(
            &[
                cell("g", "1", 100, 100, "group"),
                cell("x", "g", 10, 10, ""),
                cell("y", "1", 300, 300, ""),
            ]
            .concat(),
        );
        // The group moved by 100 both ways, and `y` went into it where it was on the page.
        let new = page(
            &[
                cell("g", "1", 200, 200, "group"),
                cell("x", "g", 10, 10, ""),
                cell("y", "g", 100, 100, ""),
            ]
            .concat(),
        );
        changes(
            &old,
            &new,
            &[
                ("g", changed(|x| x.geometry = true)),
                ("y", changed(|x| x.parent = true)),
            ],
        );
    }

    #[test]
    fn pages_pair_by_id_then_name_then_the_last_left() {
        let old = file(&[("p1", "One", ""), ("p2", "Two", ""), ("p3", "Three", "")]);
        let new = file(&[("p1", "Uno", ""), ("n2", "Two", ""), ("n3", "Tri", "")]);
        let pairs = |d: &Diff| {
            let pairs = d.pages.iter().map(|p| (p.old, p.new, p.renamed));
            pairs.collect::<Vec<_>>()
        };
        assert_eq!(
            pairs(&diff(&old, &new)),
            [
                (Some(0), Some(0), true),
                (Some(1), Some(1), false),
                (Some(2), Some(2), true),
            ]
        );
        // With two pages left on the new side, neither is taken for the one left on the old.
        let more = file(&[
            ("p1", "Uno", ""),
            ("n2", "Two", ""),
            ("n3", "Tri", ""),
            ("n4", "Four", ""),
        ]);
        assert_eq!(
            pairs(&diff(&old, &more)),
            [
                (Some(0), Some(0), true),
                (Some(1), Some(1), false),
                (None, Some(2), false),
                (None, Some(3), false),
                (Some(2), None, false),
            ]
        );
    }

    #[test]
    fn an_absent_side_adds_or_removes_every_page() {
        let one = shape("a", 10, "", "");
        let two = [shape("b", 10, "", ""), shape("c", 60, "", "")].concat();
        let f = file(&[("p1", "One", &one), ("p2", "Two", &two)]);
        let counts = |d: Diff| {
            let pages = d.pages.iter().map(|p| (p.old, p.new, p.counts()));
            pages.collect::<Vec<_>>()
        };
        assert_eq!(
            counts(diff(&File::default(), &f)),
            [(None, Some(0), (1, 0, 0)), (None, Some(1), (2, 0, 0))]
        );
        assert_eq!(
            counts(diff(&f, &File::default())),
            [(Some(0), None, (0, 1, 0)), (Some(1), None, (0, 2, 0))]
        );
    }

    #[test]
    fn cells_without_ids_pair_by_what_they_hold() {
        let loose = |label: &str| {
            format!(
                r#"<mxCell value="{label}" parent="1" vertex="1">
                <mxGeometry x="10" y="10" width="40" height="30" as="geometry"/></mxCell>"#
            )
        };
        // Read twice, each id-less cell is given another id.
        let old = page(&[loose("kept"), loose("before")].concat());
        let new = page(&[loose("kept"), loose("after")].concat());
        let d = diff(&old, &new);
        let kinds: Vec<Kind> = d.pages[0].cells.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [Kind::Added, Kind::Removed]);
    }

    #[test]
    fn bringing_a_shape_to_front_marks_only_that_shape() {
        let [a, b, c] = [("a", 10), ("b", 60), ("c", 110)].map(|(id, x)| shape(id, x, "", ""));
        let in_order = |cells: [&String; 3]| page(&cells.map(String::as_str).concat());
        let old = in_order([&a, &b, &c]);
        let order = changed(|x| x.order = true);
        changes(&old, &in_order([&b, &c, &a]), &[("a", order)]);
        changes(&old, &in_order([&c, &a, &b]), &[("c", order)]);
    }
}
