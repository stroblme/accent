//! Diagram data that preserves unknown attributes, style keys, and child elements on save.

use crate::Error;
use crate::geom::{Point, Rect};
use crate::shapes::Stencils;
use crate::style::{Color, Style, parse_num};

pub type CellId = String;

/// An XML element preserved for parsing and round-tripping unsupported content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Character data directly inside the element, entities decoded.
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        attr(&self.attrs, name)
    }
}

/// The value of `name` in an attribute list.
pub fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Set `name` in place, or append it.
pub fn set_attr(attrs: &mut Vec<(String, String)>, name: &str, value: &str) {
    match attrs.iter_mut().find(|(k, _)| k == name) {
        Some(item) => item.1 = value.to_string(),
        None => attrs.push((name.to_string(), value.to_string())),
    }
}

/// A `.drawio` file: an `<mxfile>` of pages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct File {
    /// `<mxfile>`'s attributes (`host`, `agent`, `version`, `pages`, …) in order.
    pub attrs: Vec<(String, String)>,
    pub pages: Vec<Page>,
}

impl File {
    /// Parse an `<mxfile>` or a bare `<mxGraphModel>` as one page. Empty input creates
    /// a blank page so an empty `.drawio` from New File is editable.
    pub fn from_bytes(bytes: &[u8]) -> Result<File, Error> {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(File::blank());
        }
        crate::xml::parse(bytes)
    }

    /// [`from_bytes`](Self::from_bytes) held to a budget smaller than the reader's: refused as
    /// [`Error::TooLarge`] past `elements` elements or past `inflated` bytes its compressed pages
    /// inflate to.
    pub fn from_bytes_within(
        bytes: &[u8],
        elements: usize,
        inflated: usize,
    ) -> Result<File, Error> {
        let budget = crate::xml::Budget { inflated, elements };
        match bytes.iter().all(u8::is_ascii_whitespace) {
            true => Ok(File::blank()),
            false => crate::xml::parse_within(bytes, budget),
        }
    }

    /// [`from_bytes`](Self::from_bytes) of a file past the reader's budget, read all the same.
    pub fn from_bytes_unbounded(bytes: &[u8]) -> Result<File, Error> {
        crate::xml::parse_unbounded(bytes)
    }

    /// The file as draw.io writes it, uncompressed.
    pub fn to_xml(&self) -> String {
        crate::xml::write(self)
    }

    /// One blank page, as draw.io starts a new diagram.
    pub fn blank() -> File {
        File {
            attrs: vec![("host".into(), "accent".into())],
            pages: vec![Page::blank("Page-1", &guid())],
        }
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    pub fn page(&self, i: usize) -> Result<&Page, Error> {
        self.pages.get(i).ok_or(Error::NoPage(i))
    }

    /// The pages' names as a reader is shown them, and a note's `![[x.drawio#name]]` names one:
    /// a page with none is "Page N".
    pub fn page_names(&self) -> Vec<String> {
        let names = self.pages.iter().enumerate();
        names
            .map(|(i, p)| match p.name() {
                "" => format!("Page {}", i + 1),
                name => name.to_string(),
            })
            .collect()
    }
}

/// One `<diagram>`: a page of the file, holding one `<mxGraphModel>`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Page {
    /// `<diagram>`'s attributes, `name` and `id` among them.
    pub attrs: Vec<(String, String)>,
    /// `<mxGraphModel>`'s attributes: grid, page size, background and the rest.
    pub model_attrs: Vec<(String, String)>,
    /// Every cell in document order, the root (`0`) and the layers included. Order is paint
    /// order among siblings.
    pub cells: Vec<Cell>,
    /// What the stencils packed into its file's styles may still take, which the file's pages
    /// share.
    pub(crate) stencils: Stencils,
}

/// draw.io's page when a model names none: A4 portrait at 96 dpi (`mxConstants.PAGE_FORMAT_A4_PORTRAIT`).
const DEFAULT_PAGE: (f64, f64) = (827.0, 1169.0);

impl Page {
    /// A page with the root and one layer, carrying the model attributes draw.io gives a new one.
    pub fn blank(name: &str, id: &str) -> Page {
        let pairs = [
            ("grid", "1"),
            ("gridSize", "10"),
            ("guides", "1"),
            ("tooltips", "1"),
            ("connect", "1"),
            ("arrows", "1"),
            ("fold", "1"),
            ("page", "1"),
            ("pageScale", "1"),
            ("pageWidth", "827"),
            ("pageHeight", "1169"),
            ("math", "0"),
            ("shadow", "0"),
        ];
        Page {
            attrs: vec![("name".into(), name.into()), ("id".into(), id.into())],
            model_attrs: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            cells: vec![Cell::root("0"), Cell::layer("1", "0")],
            stencils: Stencils::default(),
        }
    }

    pub fn name(&self) -> &str {
        attr(&self.attrs, "name").unwrap_or("")
    }

    pub fn set_name(&mut self, name: &str) {
        set_attr(&mut self.attrs, "name", name);
    }

    pub fn set_id(&mut self, id: &str) {
        set_attr(&mut self.attrs, "id", id);
    }

    pub fn model_attr(&self, name: &str) -> Option<&str> {
        attr(&self.model_attrs, name)
    }

    pub fn set_model_attr(&mut self, name: &str, value: Option<&str>) {
        match value {
            Some(v) => set_attr(&mut self.model_attrs, name, v),
            None => self.model_attrs.retain(|(k, _)| k != name),
        }
    }

    fn model_num(&self, name: &str) -> Option<f64> {
        self.model_attr(name).and_then(parse_num)
    }

    /// The page's size in page units.
    pub fn size(&self) -> (f64, f64) {
        (
            self.model_num("pageWidth").unwrap_or(DEFAULT_PAGE.0),
            self.model_num("pageHeight").unwrap_or(DEFAULT_PAGE.1),
        )
    }

    /// The page colour, `None` for the default (white) or `none`.
    pub fn background(&self) -> Option<Color> {
        self.model_attr("background").and_then(Color::parse)
    }

    pub fn grid_size(&self) -> f64 {
        self.model_num("gridSize")
            .filter(|g| *g > 0.0)
            .unwrap_or(10.0)
    }

    /// The grid a drag snaps to: `None` where the page has it off (`grid="0"`, draw.io's
    /// `gridEnabled`, Editor.js 1379-1393).
    pub fn grid(&self) -> Option<f64> {
        (self.model_attr("grid") != Some("0")).then(|| self.grid_size())
    }

    /// Whether a move shows guides: on unless the page says `guides="0"` (Editor.js 1395).
    pub fn guides(&self) -> bool {
        self.model_attr("guides") != Some("0")
    }

    /// Whether the page is drawn as a sheet: on unless it says `page="0"`, draw.io's Page View
    /// off (Editor.js 1457-1466).
    pub fn page_view(&self) -> bool {
        self.model_attr("page") != Some("0")
    }

    pub fn cell(&self, id: &str) -> Option<&Cell> {
        self.cells.iter().find(|c| c.id == id)
    }

    pub fn cell_mut(&mut self, id: &str) -> Option<&mut Cell> {
        self.cells.iter_mut().find(|c| c.id == id)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.cells.iter().position(|c| c.id == id)
    }

    /// The cell with no parent, which holds the layers.
    pub fn root(&self) -> Option<&Cell> {
        self.cells.iter().find(|c| c.parent.is_none())
    }

    /// The children of `id` in paint order.
    pub fn children<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Cell> + 'a {
        self.cells
            .iter()
            .filter(move |c| c.parent.as_deref() == Some(id))
    }

    /// The layers, bottom first.
    pub fn layers(&self) -> Vec<&Cell> {
        match self.root() {
            Some(root) => self.children(&root.id).collect(),
            None => Vec::new(),
        }
    }

    /// The topmost unlocked, visible layer, or `None` if none exists, so new cells
    /// remain visible and selectable. Used when no usable layer is selected.
    /// Unlike this fallback, draw.io uses its selected default parent (initially the
    /// first layer) and disables insertion when locked (`EditorUi.updateActionStates`,
    /// `Graph.isCellLocked`).
    pub fn default_parent(&self) -> Option<&str> {
        self.layers()
            .into_iter()
            .rev()
            .find(|c| c.is_visible() && !c.is_locked())
            .map(|c| c.id.as_str())
    }

    /// Whether cell `id` is drawn: it, its layer and every cell between them show (`visible`).
    pub fn is_shown(&self, id: &str) -> bool {
        let mut cell = self.cell(id);
        // Counted against a `parent` loop, as `origin_of` counts.
        for _ in 0..=self.cells.len() {
            match cell {
                Some(c) if !c.is_visible() => return false,
                Some(c) => cell = c.parent.as_deref().and_then(|p| self.cell(p)),
                None => return true,
            }
        }
        true
    }

    /// The absolute parent-vertex origin, or the page origin for cells under a layer.
    /// Edges do not offset their children this way.
    pub fn origin_of(&self, id: &str) -> Point {
        let mut at = Point::default();
        let mut i = self.index_of(id);
        // A chain longer than the page has cells has walked a `parent` loop — which a hand-edited
        // file can hold, draw.io writing none — and a cell in one is measured from the page, as a
        // cell under a layer is. Counted rather than remembered: this runs per vertex per scene.
        let mut left = self.cells.len();
        // Each parent is looked for back from what it holds first, where draw.io writes it, so
        // that a chain of groups thousands deep is read in one pass of the page.
        let parent_of = |i: usize| {
            let parent = self.cells[i].parent.as_deref()?;
            let before = self.cells[..i].iter().rposition(|c| c.id == parent);
            before.or_else(|| self.index_of(parent))
        };
        while let Some(j) = i.and_then(parent_of) {
            match left.checked_sub(1) {
                Some(rest) => left = rest,
                None => return Point::default(),
            }
            let parent = &self.cells[j];
            if parent.vertex
                && let Some(g) = &parent.geometry
                && !g.relative
            {
                at.x += g.x;
                at.y += g.y;
            }
            i = Some(j);
        }
        at
    }

    /// A vertex's rectangle in page coordinates, unrotated; `None` for edges, layers and cells
    /// with relative geometry.
    pub fn absolute_rect(&self, id: &str) -> Option<Rect> {
        let cell = self.cell(id)?;
        let g = cell
            .geometry
            .as_ref()
            .filter(|g| cell.vertex && !g.relative)?;
        let o = self.origin_of(id);
        Some(Rect::new(o.x + g.x, o.y + g.y, g.width, g.height))
    }
}

/// Label data: plain `value` text, or a user object (`<object>`, `<UserObject>`)
/// with a `label` attribute and custom attributes.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Object {
        tag: String,
        /// Everything but `id`, which is the cell's, in the order the file had.
        attrs: Vec<(String, String)>,
    },
}

impl Default for Value {
    fn default() -> Value {
        Value::Text(String::new())
    }
}

/// One `<mxCell>`: the root, a layer, a vertex or an edge.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    pub id: CellId,
    pub value: Value,
    pub style: Style,
    pub parent: Option<CellId>,
    pub source: Option<CellId>,
    pub target: Option<CellId>,
    pub vertex: bool,
    pub edge: bool,
    /// Every other `<mxCell>` attribute (`connectable`, `visible`, `collapsed`, …) verbatim.
    pub attrs: Vec<(String, String)>,
    pub geometry: Option<Geometry>,
    /// Child elements other than the geometry, verbatim.
    pub extra: Vec<Element>,
}

impl Cell {
    pub fn root(id: &str) -> Cell {
        Cell {
            id: id.into(),
            ..Cell::default()
        }
    }

    pub fn layer(id: &str, root: &str) -> Cell {
        Cell {
            id: id.into(),
            parent: Some(root.into()),
            ..Cell::default()
        }
    }

    pub fn new_vertex(id: &str, parent: &str, rect: Rect, style: &str, label: &str) -> Cell {
        Cell {
            id: id.into(),
            value: Value::Text(label.into()),
            style: Style::parse(style),
            parent: Some(parent.into()),
            vertex: true,
            geometry: Some(Geometry {
                x: rect.x,
                y: rect.y,
                width: rect.w,
                height: rect.h,
                ..Geometry::default()
            }),
            ..Cell::default()
        }
    }

    /// An edge between two cells; a missing end is left dangling at the point given for it.
    pub fn new_edge(
        id: &str,
        parent: &str,
        source: (Option<&str>, Point),
        target: (Option<&str>, Point),
        style: &str,
    ) -> Cell {
        Cell {
            id: id.into(),
            style: Style::parse(style),
            parent: Some(parent.into()),
            source: source.0.map(Into::into),
            target: target.0.map(Into::into),
            edge: true,
            // draw.io writes both terminal points on every new edge, attached or not.
            geometry: Some(Geometry {
                relative: true,
                source_point: Some(source.1),
                target_point: Some(target.1),
                ..Geometry::default()
            }),
            ..Cell::default()
        }
    }

    /// The text shown: `value`, or a user object's `label`.
    pub fn label(&self) -> &str {
        match &self.value {
            Value::Text(t) => t,
            Value::Object { attrs, .. } => attr(attrs, "label").unwrap_or(""),
        }
    }

    pub fn set_label(&mut self, text: &str) {
        match &mut self.value {
            Value::Text(t) => *t = text.to_string(),
            Value::Object { attrs, .. } => set_attr(attrs, "label", text),
        }
    }

    /// Whether the cell supports a fill (`Graph.isFillState`): every vertex and
    /// `flexArrow`, the only supported edge shape with an interior.
    pub fn takes_fill(&self) -> bool {
        self.vertex || (self.edge && self.style.resolve(true).shape() == "flexArrow")
    }

    /// Whether the label is an HTML fragment (`html=1`) rather than plain text.
    pub fn is_html(&self) -> bool {
        self.style.get("html") == Some("1")
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        attr(&self.attrs, name)
    }

    /// `visible="0"` hides a cell and everything under it.
    pub fn is_visible(&self) -> bool {
        self.attr("visible") != Some("0")
    }

    /// `locked=1` keeps a cell, and everything under it, from being picked or changed.
    pub fn is_locked(&self) -> bool {
        self.style.get("locked") == Some("1")
    }
}

/// `<mxGeometry>`. For a vertex, a rectangle relative to its parent; for an edge, its waypoints
/// and dangling ends; for a label on an edge (`relative`), a position along it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Geometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub relative: bool,
    pub offset: Option<Point>,
    pub source_point: Option<Point>,
    pub target_point: Option<Point>,
    /// The waypoints. `Some(vec![])` is an empty `<Array as="points"/>`, kept as such.
    pub points: Option<Vec<Point>>,
    pub alternate_bounds: Option<Rect>,
    /// Other attributes, verbatim.
    pub attrs: Vec<(String, String)>,
    /// Other child elements, verbatim.
    pub extra: Vec<Element>,
}

impl Geometry {
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.width, self.height)
    }
}

/// A random 20-character draw.io id (`[0-9a-zA-Z-_]`, `Editor.guid`), generated
/// using the standard library's per-process random hasher keys.
pub fn guid() -> String {
    use std::hash::{BuildHasher, Hasher};
    const ALPHABET: &[u8; 64] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-_";
    let state = std::collections::hash_map::RandomState::new();
    let mut out = String::with_capacity(20);
    let mut round = 0u64;
    while out.len() < 20 {
        let mut h = state.build_hasher();
        h.write_u64(round);
        let mut bits = h.finish();
        round += 1;
        for _ in 0..10 {
            if out.len() == 20 {
                break;
            }
            out.push(ALPHABET[(bits & 63) as usize] as char);
            bits >>= 6;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Page {
        let mut p = Page::blank("P", "p");
        p.cells.push(Cell::new_vertex(
            "g",
            "1",
            Rect::new(100.0, 50.0, 200.0, 100.0),
            "group",
            "",
        ));
        p.cells.push(Cell::new_vertex(
            "a",
            "g",
            Rect::new(10.0, 20.0, 30.0, 40.0),
            "",
            "A",
        ));
        p
    }

    #[test]
    fn children_are_placed_from_their_parent() {
        let p = page();
        assert_eq!(
            p.absolute_rect("a"),
            Some(Rect::new(110.0, 70.0, 30.0, 40.0))
        );
        assert_eq!(p.default_parent(), Some("1"));
    }

    #[test]
    fn a_blank_page_has_the_default_size_and_grid() {
        let p = Page::blank("Page-1", "x");
        assert_eq!(p.size(), (827.0, 1169.0));
        assert_eq!(p.grid_size(), 10.0);
        assert_eq!(p.background(), None);
        assert_eq!(p.name(), "Page-1");
    }

    #[test]
    fn a_page_with_the_grid_off_snaps_to_nothing() {
        let mut p = Page::blank("P", "x");
        p.set_model_attr("gridSize", Some("20"));
        assert_eq!(p.grid(), Some(20.0));
        p.set_model_attr("grid", None);
        assert_eq!(p.grid(), Some(20.0), "draw.io's default is on");
        p.set_model_attr("grid", Some("0"));
        assert_eq!(p.grid(), None);
        assert!(p.guides());
        p.set_model_attr("guides", Some("0"));
        assert!(!p.guides());
    }

    #[test]
    fn guids_look_like_draw_io_ids_and_differ() {
        let (a, b) = (guid(), guid());
        assert_eq!(a.len(), 20);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
        assert_ne!(a, b);
    }

    #[test]
    fn a_user_object_labels_through_its_attribute() {
        let mut c = Cell {
            value: Value::Object {
                tag: "object".into(),
                attrs: vec![
                    ("label".into(), "%AUTHOR%".into()),
                    ("AUTHOR".into(), "M".into()),
                ],
            },
            ..Cell::default()
        };
        assert_eq!(c.label(), "%AUTHOR%");
        c.set_label("x");
        assert_eq!(c.label(), "x");
    }

    #[test]
    fn shapes_and_flex_arrows_take_a_fill_and_a_line_does_not() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let edge = |style| {
            Cell::new_edge(
                "e",
                "1",
                (None, Point::default()),
                (None, rect.centre()),
                style,
            )
        };
        assert!(Cell::new_vertex("v", "1", rect, "text;", "").takes_fill());
        assert!(edge("shape=flexArrow;").takes_fill());
        assert!(!edge("endArrow=block;").takes_fill());
    }

    /// A hand-edited file can contain a self-parent; opening it must not loop
    /// while traversing ancestors.
    #[test]
    fn a_cell_parented_to_itself_does_not_hang() {
        let mut p = Page::blank("P", "p");
        p.cells.push(Cell::new_vertex(
            "A",
            "A",
            Rect::new(10.0, 20.0, 30.0, 40.0),
            "",
            "",
        ));
        // Measured from the page: a cell in a parent loop has no origin to be offset from.
        assert_eq!(p.origin_of("A"), Point::default());
        assert_eq!(
            p.absolute_rect("A"),
            Some(Rect::new(10.0, 20.0, 30.0, 40.0))
        );
    }
}
