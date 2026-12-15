//! The `edit` module's tests.

use super::*;
use crate::scene::scene;

/// An editor on one page holding `cells` after the root and the layer.
fn open(cells: impl IntoIterator<Item = Cell>) -> Editor {
    let mut page = Page::blank("P", "p");
    page.cells.extend(cells);
    Editor::new(File {
        attrs: Vec::new(),
        pages: vec![page],
    })
}

/// Boxes `a` and `b`, joined by `e` through one waypoint.
fn editor() -> Editor {
    let square = |id, x| Cell::new_vertex(id, "1", Rect::new(x, 0.0, 40.0, 40.0), "", id);
    let mut e = Cell::new_edge(
        "e",
        "1",
        (Some("a"), Point::new(40.0, 20.0)),
        (Some("b"), Point::new(100.0, 20.0)),
        "",
    );
    e.geometry.as_mut().unwrap().points = Some(vec![Point::new(70.0, 60.0)]);
    open([square("a", 0.0), square("b", 100.0), e])
}

fn list(ids: &[&str]) -> Vec<CellId> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn order(e: &Editor) -> Vec<&str> {
    e.file.pages[0]
        .cells
        .iter()
        .map(|c| c.id.as_str())
        .collect()
}

fn geometry<'a>(e: &'a Editor, id: &str) -> &'a Geometry {
    let cell = e.file.pages[0].cell(id);
    cell.and_then(|c| c.geometry.as_ref()).unwrap()
}

#[test]
fn file_style_default_is_saved_and_undoable() {
    let mut e = editor();
    e.set_file_attr("accentStyleRect", "rounded=1;fillColor=#ff0000;");
    assert_eq!(
        crate::model::attr(&e.file().attrs, "accentStyleRect"),
        Some("rounded=1;fillColor=#ff0000;")
    );
    assert!(e.dirty() && e.can_undo());
    let written = e.file().to_xml();
    assert_eq!(
        crate::model::attr(
            &File::from_bytes(written.as_bytes()).unwrap().attrs,
            "accentStyleRect"
        ),
        Some("rounded=1;fillColor=#ff0000;")
    );
    e.mark_saved();
    e.set_file_attr("accentStyleRect", "rounded=0;");
    assert!(e.undo());
    assert_eq!(
        crate::model::attr(&e.file().attrs, "accentStyleRect"),
        Some("rounded=1;fillColor=#ff0000;")
    );
    assert!(e.undo());
    assert_eq!(crate::model::attr(&e.file().attrs, "accentStyleRect"), None);
    assert!(e.redo());
    assert_eq!(
        crate::model::attr(&e.file().attrs, "accentStyleRect"),
        Some("rounded=1;fillColor=#ff0000;")
    );
    e.clear_file_attr("accentStyleRect");
    assert_eq!(crate::model::attr(&e.file().attrs, "accentStyleRect"), None);
    assert!(e.undo());
    assert_eq!(
        crate::model::attr(&e.file().attrs, "accentStyleRect"),
        Some("rounded=1;fillColor=#ff0000;")
    );
}

#[test]
fn undo_redo_restore_cells_and_dirty() {
    let mut e = editor();
    let before = e.page(0).unwrap().clone();
    assert!(!e.dirty() && !e.can_undo() && !e.undo());
    let id = e
        .add_vertex(0, None, Rect::new(0.0, 100.0, 10.0, 10.0), "", "C")
        .unwrap();
    assert!(e.dirty() && e.can_undo() && !e.can_redo());
    e.mark_saved();
    assert!(!e.dirty());
    assert!(e.undo());
    assert_eq!(e.page(0).unwrap(), &before);
    assert!(e.dirty() && e.can_redo());
    assert!(e.redo());
    assert!(e.page(0).unwrap().cell(&id).is_some());
    assert!(!e.redo());
    e.undo();
    e.set_style(0, &list(&["a"]), "rounded", Some("1")).unwrap();
    assert!(!e.can_redo(), "a new change drops the steps to redo");
}

#[test]
fn new_ids_are_unique_and_draw_io_shaped() {
    let mut e = editor();
    let taken = format!("{}-1", e.ids.prefix);
    e.file.pages[0]
        .cells
        .push(Cell::new_vertex(&taken, "1", Rect::default(), "", ""));
    let made: Vec<CellId> = (0..3)
        .map(|_| e.add_vertex(0, None, Rect::default(), "", "").unwrap())
        .collect();
    assert!(!made.contains(&taken), "an id on the page is skipped");
    for id in &made {
        let (prefix, n) = id.rsplit_once('-').unwrap();
        let guid_char = |c: u8| c.is_ascii_alphanumeric() || c == b'-' || c == b'_';
        assert!(prefix.len() == 20 && prefix.bytes().all(guid_char), "{id}");
        assert!(
            !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()),
            "{id}"
        );
    }
    assert_eq!(made.iter().collect::<HashSet<_>>().len(), made.len());
}

#[test]
fn new_cells_go_into_the_current_layer_else_the_topmost_open_one() {
    let locked = |id| Cell {
        style: Style::parse("locked=1;"),
        ..Cell::layer(id, "0")
    };
    let hidden = Cell {
        attrs: vec![("visible".into(), "0".into())],
        ..Cell::layer("3", "0")
    };
    let mut e = open([Cell::layer("2", "0"), hidden]);
    e.file.pages[0].cells[1] = locked("1");
    // Picked, but locked: the topmost layer neither locked nor hidden takes them.
    e.set_current_layer(Some("1".into()));
    assert_eq!(e.current_layer(0), Some("1"));
    let v = e.add_vertex(0, None, Rect::default(), "", "").unwrap();
    let ends = (None, Point::default());
    let f = e.add_edge(0, ends, ends, "").unwrap();
    let parent = |e: &Editor, id: &str| e.page(0).unwrap().cell(id).unwrap().parent.clone();
    assert_eq!(parent(&e, &v).as_deref(), Some("2"));
    assert_eq!(parent(&e, &f).as_deref(), Some("2"));
    e.set_visible(0, "3", true).unwrap();
    e.set_current_layer(None);
    assert_eq!(e.current_layer(0), Some("3"));
    let v = e.add_vertex(0, None, Rect::default(), "", "").unwrap();
    assert_eq!(parent(&e, &v).as_deref(), Some("3"));

    let mut e = open(Vec::new());
    e.file.pages[0].cells[1] = locked("1");
    let r = e.add_vertex(0, None, Rect::default(), "", "");
    assert!(matches!(
        r,
        Err(Error::Refused(
            "every layer on this page is locked or hidden"
        ))
    ));
    assert!(!e.can_undo());
}

#[test]
fn a_pasted_style_gives_its_look_and_keeps_the_shape() {
    let cell = |id, style| Cell::new_vertex(id, "1", Rect::default(), style, "");
    let mut e = open([
        cell("r", "rounded=1;strokeColor=#0000ff;html=1;"),
        cell("t", "text;html=1;"),
        Cell::new_edge(
            "f",
            "1",
            (None, Point::default()),
            (None, Point::default()),
            "",
        ),
    ]);
    let from = Style::parse(
        "ellipse;fillColor=#ff0000;dashed=1;fontSize=20;endArrow=block;\
         fillOpacity=40;strokeOpacity=70;textOpacity=60;",
    );
    e.paste_style(0, &list(&["r", "t", "f"]), &from).unwrap();
    let style = |e: &Editor, id: &str| e.page(0).unwrap().cell(id).unwrap().style.to_string();
    // The default stroke drawn again, the fades with their colours, the arrow head an edge's
    // alone.
    assert_eq!(
        style(&e, "r"),
        "strokeColor=default;html=1;dashed=1;fillColor=#ff0000;fillOpacity=40;strokeOpacity=70;\
         fontSize=20;textOpacity=60;"
    );
    assert_eq!(style(&e, "t"), "text;html=1;fontSize=20;textOpacity=60;");
    assert_eq!(
        style(&e, "f"),
        "dashed=1;fillColor=#ff0000;fillOpacity=40;strokeOpacity=70;fontSize=20;textOpacity=60;\
         endArrow=block;"
    );
    // A look drawn without a fill takes the fill off.
    e.paste_style(0, &list(&["r"]), &Style::parse("text;"))
        .unwrap();
    assert!(style(&e, "r").contains("fillColor=none;"));
    assert_eq!(e.undo.len(), 2, "one step each");
}

#[test]
fn bold_sets_its_bit_on_each_cell_and_keeps_the_others() {
    let cell = |id, style| Cell::new_vertex(id, "1", Rect::default(), style, "");
    let mut e = open([cell("i", "fontStyle=2;"), cell("p", "html=1;")]);
    let bits = |e: &Editor| {
        ["i", "p"].map(|id| {
            e.page(0)
                .unwrap()
                .cell(id)
                .unwrap()
                .style
                .get("fontStyle")
                .map(str::to_string)
        })
    };
    e.set_style_flags(0, &list(&["i", "p"]), "fontStyle", 1, true)
        .unwrap();
    assert_eq!(bits(&e), [Some("3".into()), Some("1".into())]);
    e.set_style_flags(0, &list(&["i", "p"]), "fontStyle", 1, false)
        .unwrap();
    assert_eq!(bits(&e), [Some("2".into()), Some("0".into())]);
    assert_eq!(e.undo.len(), 2, "one step each");
}

#[test]
fn fixed_corners_keep_each_shape_s_corner_and_then_share_one_size() {
    let cell = |id, w, h, style| Cell::new_vertex(id, "1", Rect::new(0.0, 0.0, w, h), style, "");
    let mut e = open([
        cell("small", 100.0, 40.0, "rounded=1;"),
        cell("big", 300.0, 120.0, "rounded=1;arcSize=10;"),
        cell("hex", 100.0, 40.0, "shape=hexagon;rounded=1;arcSize=10;"),
    ]);
    let ids = list(&["small", "big", "hex"]);
    e.fix(0, &ids, Fixed::Corner, true).unwrap();
    let style = |e: &Editor, id: &str| e.page(0).unwrap().cell(id).unwrap().style.to_string();
    // 15 % of the 40 side and 10 % of the 120 one, as twice the radius.
    assert_eq!(
        style(&e, "small"),
        "rounded=1;absoluteArcSize=1;arcSize=12;"
    );
    assert_eq!(style(&e, "big"), "rounded=1;arcSize=24;absoluteArcSize=1;");
    assert_eq!(
        style(&e, "hex"),
        "shape=hexagon;rounded=1;arcSize=10;",
        "already units"
    );
    assert_eq!(e.undo.len(), 1, "one step");
    // One size for both, then back to each one's share of its side.
    e.set_styles(0, &ids[..2], &[("arcSize", Some("20"))])
        .unwrap();
    e.fix(0, &ids, Fixed::Corner, false).unwrap();
    assert_eq!(style(&e, "small"), "rounded=1;arcSize=25;");
    assert_eq!(style(&e, "big"), "rounded=1;arcSize=8.33;");
    e.fix(0, &ids, Fixed::Corner, false).unwrap();
    assert_eq!(e.undo.len(), 3, "nothing to let grow is no step");
}

#[test]
fn a_fixed_size_reaches_as_far_into_each_shape_and_back() {
    let cell = |id, w, style| Cell::new_vertex(id, "1", Rect::new(0.0, 0.0, w, 60.0), style, "");
    let mut e = open([
        cell("p", 120.0, "shape=parallelogram;"),
        cell("h", 300.0, "shape=hexagon;size=0.1;"),
        cell("r", 120.0, "rounded=1;"),
    ]);
    let ids = list(&["p", "h", "r"]);
    let style = |e: &Editor, id: &str| e.page(0).unwrap().cell(id).unwrap().style.to_string();
    e.fix(0, &ids, Fixed::Size, true).unwrap();
    // A fifth of 120 and a tenth of 300, as lengths; a rectangle has no size to fix.
    assert_eq!(style(&e, "p"), "shape=parallelogram;fixedSize=1;size=24;");
    assert_eq!(style(&e, "h"), "shape=hexagon;size=30;fixedSize=1;");
    assert_eq!(style(&e, "r"), "rounded=1;");
    e.fix(0, &ids, Fixed::Size, false).unwrap();
    assert_eq!(style(&e, "p"), "shape=parallelogram;size=0.2;");
    assert_eq!(style(&e, "h"), "shape=hexagon;size=0.1;");
    assert_eq!(e.undo.len(), 2, "a step each");
}

#[test]
fn layers_are_added_locked_hidden_reordered_and_deleted_a_step_each() {
    let mut e = editor();
    let layers = |e: &Editor| -> Vec<String> {
        let page = e.page(0).unwrap();
        page.layers().iter().map(|l| l.id.clone()).collect()
    };
    let top = e.add_layer(0, "Untitled Layer").unwrap();
    assert_eq!(layers(&e), ["1", top.as_str()]);
    assert_eq!(e.current_layer(0), Some(top.as_str()));
    let v = e.add_vertex(0, None, Rect::default(), "", "").unwrap();
    let ends = (Some("a"), Point::default());
    let f = e
        .add_edge(0, ends, (Some(&v), Point::default()), "")
        .unwrap();
    e.set_style(0, std::slice::from_ref(&top), "locked", Some("1"))
        .unwrap();
    e.set_visible(0, "1", false).unwrap();
    e.rename_layer(0, &top, "Top").unwrap();
    // Written as draw.io writes them, and read back.
    let read = File::from_bytes(e.file().to_xml().as_bytes()).unwrap();
    let page = &read.pages[0];
    assert!(!page.cell("1").unwrap().is_visible());
    let layer = page.cell(&top).unwrap();
    assert!(layer.is_locked() && layer.label() == "Top");
    assert_eq!(page.default_parent(), None);
    e.reorder(0, std::slice::from_ref(&top), ZOrder::Backward)
        .unwrap();
    assert_eq!(layers(&e), [top.as_str(), "1"]);
    // Its cells go with it, and the edge from a shape on another layer to one of them.
    e.delete_layer(0, &top).unwrap();
    assert_eq!(layers(&e), ["1"]);
    assert_eq!(order(&e), ["0", "1", "a", "b", "e"]);
    assert!(matches!(
        e.delete_layer(0, "1"),
        Err(Error::Refused("a page keeps at least one layer"))
    ));
    assert_eq!(e.undo.len(), 8, "one step each");
    e.undo();
    let page = e.page(0).unwrap();
    assert!(page.cell(&v).is_some() && page.cell(&f).is_some());
}

#[test]
fn a_vertex_in_a_group_is_stored_relative() {
    let mut e = editor();
    let group = Rect::new(100.0, 50.0, 200.0, 100.0);
    let g = e.add_vertex(0, None, group, "", "").unwrap();
    let r = Rect::new(110.0, 70.0, 30.0, 40.0);
    let c = e.add_vertex(0, Some(&g), r, "", "").unwrap();
    assert_eq!(geometry(&e, &c).rect(), Rect::new(10.0, 20.0, 30.0, 40.0));
    assert_eq!(e.page(0).unwrap().absolute_rect(&c), Some(r));
    e.resize(0, &c, Rect::new(120.0, 60.0, 50.0, 50.0), false)
        .unwrap();
    assert_eq!(geometry(&e, &c).rect(), Rect::new(20.0, 10.0, 50.0, 50.0));
}

#[test]
fn an_edge_moved_on_its_own_lets_go_of_its_shapes_where_it_is_drawn() {
    let mut e = editor();
    let shown = scene(e.page(0).unwrap());
    let drawn = shown.route("e").unwrap().to_vec();
    e.move_cells(0, &list(&["e"]), 10.0, 5.0, &shown).unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert_eq!(
        (cell.source.as_deref(), cell.target.as_deref()),
        (None, None)
    );
    let g = geometry(&e, "e");
    let shifted = |p: Point| Some(Point::new(p.x + 10.0, p.y + 5.0));
    assert_eq!(g.source_point, shifted(drawn[0]));
    assert_eq!(g.target_point, shifted(drawn[drawn.len() - 1]));
    assert_eq!(g.points, Some(vec![Point::new(80.0, 65.0)]));
    // Moved with one of its shapes, it keeps that end and lets go of the other.
    let mut e = editor();
    let drawn = scene(e.page(0).unwrap());
    e.move_cells(0, &list(&["a", "e"]), 10.0, 0.0, &drawn)
        .unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert_eq!(
        (cell.source.as_deref(), cell.target.as_deref()),
        (Some("a"), None)
    );
}

#[test]
fn a_move_started_once_shifts_as_move_cells_does() {
    let page = editor().page(0).unwrap().clone();
    let ids = list(&["a", "e"]);
    let (mut started, mut whole) = (page.clone(), page.clone());
    let drawn = scene(&page);
    let moving = start_move(&mut started, &ids, &drawn).unwrap();
    assert_eq!(moving.count, 2);
    for (dx, dy) in [(10.0, 5.0), (-30.0, 20.0)] {
        let mut shifted = started.clone();
        moving.shift(&mut shifted, dx, dy);
        let mut moved = page.clone();
        move_cells(&mut moved, &ids, dx, dy, &drawn).unwrap();
        assert_eq!(shifted, moved);
    }
    assert!(matches!(
        start_move(&mut whole, &list(&["nope"]), &drawn),
        Err(Error::NoCell(_))
    ));
}

#[test]
fn an_end_pins_floats_or_dangles() {
    let mut e = editor();
    let pin = Constraint {
        point: Point::new(0.5, 0.0),
        dx: 0.0,
        dy: 0.0,
        perimeter: false,
    };
    e.set_end(0, "e", false, (Some("a"), Point::default()), Some(&pin))
        .unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert_eq!(cell.target.as_deref(), Some("a"));
    let style = cell.style.to_string();
    assert!(
        style.contains("entryX=0.5") && style.contains("entryPerimeter=0"),
        "{style}"
    );
    // Floating on b: the constraint goes.
    e.set_end(0, "e", false, (Some("b"), Point::default()), None)
        .unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert!(!cell.style.to_string().contains("entry"));
    // Dangling: the point is the end.
    e.set_end(0, "e", true, (None, Point::new(5.0, 6.0)), None)
        .unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert_eq!(cell.source, None);
    assert_eq!(geometry(&e, "e").source_point, Some(Point::new(5.0, 6.0)));
    assert!(matches!(
        e.set_end(0, "a", true, (None, Point::default()), None),
        Err(Error::Refused(_))
    ));
    e.set_points(0, "e", &[Point::new(1.0, 2.0)]).unwrap();
    assert_eq!(geometry(&e, "e").points, Some(vec![Point::new(1.0, 2.0)]));
    e.set_points(0, "e", &[]).unwrap();
    assert_eq!(geometry(&e, "e").points, None);
}

#[test]
fn a_free_end_takes_the_point_typed_in_its_group() {
    // In group g at (100, 50), the line's start is free and its end is on box a.
    let group = Cell::new_vertex("g", "1", Rect::new(100.0, 50.0, 200.0, 100.0), "group", "");
    let a = Cell::new_vertex("a", "g", Rect::new(0.0, 0.0, 40.0, 40.0), "", "a");
    let start = (None, Point::new(10.0, 20.0));
    let line = Cell::new_edge(
        "l",
        "g",
        start,
        (Some("a"), Point::new(5.0, 5.0)),
        "exitX=1;",
    );
    let mut e = open([group, a, line]);
    e.place_end(0, "l", true, Point::new(60.5, 70.0)).unwrap();
    let g = geometry(&e, "l");
    assert_eq!(g.source_point, Some(Point::new(60.5, 70.0)));
    assert_eq!(g.target_point, Some(Point::new(5.0, 5.0)));
    let style = e.page(0).unwrap().cell("l").unwrap().style.to_string();
    assert_eq!(style, "exitX=1;");
    assert!(matches!(
        e.place_end(0, "l", false, Point::default()),
        Err(Error::Refused(_))
    ));
    assert!(e.undo() && geometry(&e, "l").source_point == Some(start.1));
    assert!(!e.can_undo());
}

#[test]
fn clear_waypoints_takes_them_off_the_edges_on_a_shape_and_puts_the_label_back() {
    let mut e = editor();
    // `e`'s label moved off its middle, and a locked edge on `a` with a waypoint of its own.
    let line = [Point::new(0.0, 0.0), Point::new(100.0, 0.0)];
    e.move_label(0, "e", &line, Point::new(25.0, 10.0)).unwrap();
    let (on_a, off) = ((Some("a"), Point::default()), (None, Point::new(0.0, 90.0)));
    let mut pinned = Cell::new_edge("l", "1", on_a, off, "locked=1;");
    pinned.geometry.as_mut().unwrap().points = Some(vec![Point::new(20.0, 80.0)]);
    e.file.pages[0].cells.push(pinned);
    let looped = Some("1");
    e.set_style(0, &list(&["e"]), "innerLoopWaypoints", looped)
        .unwrap();
    let steps = e.undo.len();
    e.clear_points(0, &list(&["a"])).unwrap();
    let g = geometry(&e, "e");
    assert_eq!((g.points.clone(), g.x, g.y), (None, 0.0, 0.0));
    assert_eq!(g.offset, None);
    let style = &e.page(0).unwrap().cell("e").unwrap().style;
    assert_eq!(style.get("innerLoopWaypoints"), None);
    assert_eq!(geometry(&e, "l").points, Some(vec![Point::new(20.0, 80.0)]));
    assert_eq!(e.undo.len(), steps + 1);
    assert!(e.undo() && geometry(&e, "e").points == Some(vec![Point::new(70.0, 60.0)]));
}

/// An elbow turned the other way and back, each time one step, `elbow` written either way.
#[test]
fn an_elbow_flips_between_horizontal_and_vertical() {
    let mut e = editor();
    e.set_style(0, &list(&["e"]), "edgeStyle", Some("elbowEdgeStyle"))
        .unwrap();
    let elbow = |e: &Editor| {
        let style = &e.page(0).unwrap().cell("e").unwrap().style;
        style.get("elbow").map(str::to_string)
    };
    let steps = e.undo.len();
    e.flip_edge(0, "e").unwrap();
    assert_eq!(elbow(&e).as_deref(), Some("vertical"));
    e.flip_edge(0, "e").unwrap();
    assert_eq!(elbow(&e).as_deref(), Some("horizontal"));
    assert_eq!(e.undo.len(), steps + 2);
    assert!(e.undo() && elbow(&e).as_deref() == Some("vertical"));
    assert!(matches!(e.flip_edge(0, "a"), Err(Error::Refused(_))));
}

#[test]
fn a_line_turns_its_ends_and_waypoints_about_a_point() {
    let mut line = Cell::new_edge(
        "l",
        "1",
        (None, Point::new(0.0, 50.0)),
        (None, Point::new(100.0, 50.0)),
        "",
    );
    line.geometry.as_mut().unwrap().points = Some(vec![Point::new(50.0, 20.0)]);
    let mut e = open([line]);
    e.turn_edge(0, "l", Point::new(50.0, 50.0), 90.0).unwrap();
    let g = geometry(&e, "l");
    assert_eq!(g.source_point, Some(Point::new(50.0, 0.0)));
    assert_eq!(g.target_point, Some(Point::new(50.0, 100.0)));
    assert_eq!(g.points, Some(vec![Point::new(80.0, 50.0)]));
    assert!(e.undo() && geometry(&e, "l").source_point == Some(Point::new(0.0, 50.0)));
}

#[test]
fn an_edge_label_moves_along_and_off_its_edge() {
    let mut e = editor();
    let route = [Point::new(0.0, 0.0), Point::new(100.0, 0.0)];
    // A quarter of the way along, 10 below the line.
    e.move_label(0, "e", &route, Point::new(25.0, 10.0))
        .unwrap();
    let g = geometry(&e, "e");
    assert_eq!((g.x, g.y, g.offset), (-0.5, -10.0, Some(Point::default())));
    assert_eq!(
        crate::scene::edge_label_at(&route, g),
        Point::new(25.0, 10.0)
    );
    // Beyond the end: at the end, as far across as it is away, the rest as offset.
    e.move_label(0, "e", &route, Point::new(130.0, 0.0))
        .unwrap();
    let g = geometry(&e, "e");
    assert_eq!((g.x, g.y), (1.0, 30.0));
    assert_eq!(g.offset, Some(Point::new(30.0, 30.0)));
    assert_eq!(
        crate::scene::edge_label_at(&route, g),
        Point::new(130.0, 0.0)
    );
}

#[test]
fn a_group_holds_its_cells_where_they_were_and_ungrouping_lets_them_go() {
    let mut e = editor();
    // One cell is not a group.
    assert_eq!(e.group(0, &list(&["a"])).unwrap(), None);
    let g = e.group(0, &list(&["b", "a", "e"])).unwrap().unwrap();
    let page = e.page(0).unwrap();
    assert_eq!(order(&e), ["0", "1", &g, "a", "b", "e"]);
    let group = page.cell(&g).unwrap();
    assert_eq!(group.style.to_string(), "group;");
    // Boxes a and b, and the edge's waypoint (70, 60): the group is sized to them.
    assert_eq!(geometry(&e, &g).rect(), Rect::new(0.0, 0.0, 140.0, 60.0));
    assert_eq!(
        e.page(0).unwrap().absolute_rect("b"),
        Some(Rect::new(100.0, 0.0, 40.0, 40.0))
    );
    // Moved as one, then ungrouped: the transparent group goes, the cells stay put.
    e.move_cells(0, &list(&[g.as_str()]), 10.0, 5.0, &Scene::default())
        .unwrap();
    let chosen = e.ungroup(0, std::slice::from_ref(&g)).unwrap();
    assert_eq!(chosen, list(&["a", "b", "e"]));
    assert!(e.page(0).unwrap().cell(&g).is_none());
    assert_eq!(geometry(&e, "b").rect(), Rect::new(110.0, 5.0, 40.0, 40.0));
    assert_eq!(geometry(&e, "e").points, Some(vec![Point::new(80.0, 65.0)]));
    // A group with a fill of its own stays, as a shape.
    let g = e.group(0, &list(&["a", "b"])).unwrap().unwrap();
    e.set_style(0, std::slice::from_ref(&g), "fillColor", Some("#ff0000"))
        .unwrap();
    let chosen = e.ungroup(0, std::slice::from_ref(&g)).unwrap();
    assert_eq!(chosen, list(&["a", "b", g.as_str()]));
    assert!(
        e.page(0)
            .unwrap()
            .cell(&g)
            .unwrap()
            .style
            .to_string()
            .contains("container=0")
    );
}

#[test]
fn a_paste_into_a_group_is_placed_from_its_corner() {
    let mut e = open([
        Cell::new_vertex("g", "1", Rect::new(100.0, 50.0, 100.0, 50.0), "group", ""),
        Cell::new_vertex("c", "g", Rect::new(0.0, 0.0, 40.0, 40.0), "", "c"),
    ]);
    let drawn = crate::scene::scene(e.page(0).unwrap());
    let xml = crate::clipboard::copy(e.page(0).unwrap(), &list(&["c"]), &drawn);
    let from = crate::clipboard::pages_in(&xml);
    let pasted = e.paste(0, Some("g"), &from, 10.0, 20.0).unwrap();
    let copy = e.page(0).unwrap().cell(&pasted[0]).unwrap();
    assert_eq!(copy.parent.as_deref(), Some("g"));
    // A grid step from c, as on the layer, in g's own coordinates, g fitted to hold both.
    assert_eq!(
        geometry(&e, &pasted[0]).rect(),
        Rect::new(10.0, 20.0, 40.0, 40.0)
    );
    let grown = geometry(&e, "g").rect();
    assert_eq!(grown, Rect::new(100.0, 50.0, 50.0, 60.0));
    assert!(e.undo());
    assert!(e.page(0).unwrap().cell(&pasted[0]).is_none());
}

#[test]
fn a_paste_takes_fresh_ids_on_the_current_layer_and_a_cut_lets_edges_go() {
    let mut e = editor();
    let drawn = crate::scene::scene(e.page(0).unwrap());
    let xml = crate::clipboard::copy(e.page(0).unwrap(), &list(&["a", "e"]), &drawn);
    let from = crate::clipboard::pages_in(&xml);
    let pasted = e.paste(0, None, &from, 10.0, 10.0).unwrap();
    assert_eq!(pasted.len(), 2);
    let page = e.page(0).unwrap();
    let (a2, e2) = (
        page.cell(&pasted[0]).unwrap(),
        page.cell(&pasted[1]).unwrap(),
    );
    assert_eq!(a2.parent.as_deref(), Some("1"));
    assert_eq!(
        a2.geometry.as_ref().unwrap().rect(),
        Rect::new(10.0, 10.0, 40.0, 40.0)
    );
    // The pasted edge is on the pasted shape and let go of b, which was not copied.
    assert_eq!(
        (e2.source.as_ref(), e2.target.as_ref()),
        (Some(&pasted[0]), None)
    );
    assert_eq!(order(&e).len(), 7);
    // A file of two pages: the first onto the page, the second a page of its own.
    let file = format!(
        "<mxfile><diagram name=\"One\" id=\"x\">{xml}</diagram><diagram id=\"y\">{xml}</diagram></mxfile>"
    );
    let before = e.file().pages.len();
    e.rename_page(0, "Page-2").unwrap();
    let pasted = e
        .paste(0, None, &crate::clipboard::pages_in(&file), 0.0, 0.0)
        .unwrap();
    assert_eq!((pasted.len(), e.file().pages.len()), (2, before + 1));
    let added = &e.file().pages[before];
    assert_eq!(added.name(), "Page-3", "Page-2 is taken");
    assert_ne!(crate::model::attr(&added.attrs, "id"), Some("y"));
    assert!(e.undo());
    assert_eq!(e.file().pages.len(), before);
    // A cut keeps the edge, loose where it was drawn.
    let mut e = editor();
    let drawn = crate::scene::scene(e.page(0).unwrap());
    e.remove(0, &list(&["b"]), &drawn).unwrap();
    let cell = e.page(0).unwrap().cell("e").unwrap();
    assert_eq!(cell.target, None);
    let end = drawn.route("e").unwrap().last().copied();
    assert_eq!(geometry(&e, "e").target_point, end);
}

#[test]
fn move_takes_edges_between_moved_cells() {
    let mut e = editor();
    let c = e
        .add_vertex(0, None, Rect::new(0.0, 200.0, 40.0, 40.0), "", "")
        .unwrap();
    let f = e
        .add_edge(
            0,
            (Some("a"), Point::default()),
            (Some(&c), Point::default()),
            "",
        )
        .unwrap();
    let drawn = scene(e.page(0).unwrap());
    e.move_cells(0, &list(&["a", "b"]), 10.0, 5.0, &drawn)
        .unwrap();
    assert_eq!(geometry(&e, "a").rect(), Rect::new(10.0, 5.0, 40.0, 40.0));
    assert_eq!(geometry(&e, "b").x, 110.0);
    assert_eq!(geometry(&e, "e").points, Some(vec![Point::new(80.0, 65.0)]));
    assert_eq!(
        geometry(&e, &f).source_point,
        Some(Point::default()),
        "an edge with one end moved stays"
    );
    let group = Rect::new(300.0, 0.0, 100.0, 100.0);
    let g = e.add_vertex(0, None, group, "", "").unwrap();
    let inner = Rect::new(310.0, 10.0, 10.0, 10.0);
    let inner = e.add_vertex(0, Some(&g), inner, "", "").unwrap();
    let drawn = scene(e.page(0).unwrap());
    e.move_cells(0, &[g.clone(), inner.clone()], 5.0, 0.0, &drawn)
        .unwrap();
    assert_eq!(geometry(&e, &g).x, 305.0);
    assert_eq!(
        geometry(&e, &inner).x,
        10.0,
        "a child moves with its shape, not again"
    );
}

#[test]
fn delete_removes_connected_edges() {
    let mut e = editor();
    let mut label = Cell::new_vertex("l", "e", Rect::default(), "edgeLabel", "x");
    label.geometry.as_mut().unwrap().relative = true;
    e.file.pages[0].cells.push(label);
    e.delete(0, &list(&["0", "1"])).unwrap();
    assert!(!e.can_undo(), "the root and the layer stay");
    e.delete(0, &list(&["a"])).unwrap();
    assert_eq!(order(&e), ["0", "1", "b"]);
}

#[test]
fn duplicate_remaps_terminals_and_offsets() {
    let mut e = editor();
    let made = e.duplicate(0, &list(&["a", "b", "e"]), true).unwrap();
    let [a2, b2, e2] = &made[..] else {
        panic!("{made:?}")
    };
    assert_eq!(order(&e), ["0", "1", "a", a2, "b", b2, "e", e2]);
    let copy = e.page(0).unwrap().cell(e2).unwrap();
    assert_eq!(copy.source.as_ref(), Some(a2));
    assert_eq!(copy.target.as_ref(), Some(b2));
    assert_eq!(geometry(&e, e2).points, Some(vec![Point::new(80.0, 70.0)]));
    assert_eq!(geometry(&e, a2).rect(), Rect::new(10.0, 10.0, 40.0, 40.0));
    let alone = e.duplicate(0, &list(&["e"]), true).unwrap();
    let copy = e.page(0).unwrap().cell(&alone[0]).unwrap();
    assert_eq!(
        (copy.source.as_deref(), copy.target.as_deref()),
        (Some("a"), Some("b")),
        "an edge copied alone keeps its ends"
    );
    // A grid step of the page off, and without the offset (Preferences → Diagrams) on its
    // original.
    e.set_page_attr(0, "gridSize", Some("25")).unwrap();
    let stepped = e.duplicate(0, &list(&["a"]), true).unwrap();
    assert_eq!(
        geometry(&e, &stepped[0]).rect(),
        Rect::new(25.0, 25.0, 40.0, 40.0)
    );
    let on = e.duplicate(0, &list(&["a"]), false).unwrap();
    assert_eq!(geometry(&e, &on[0]).rect(), geometry(&e, "a").rect());
}

#[test]
fn only_what_is_editable_is_ordered() {
    let cell = |id: &str, parent: &str, style: &str| {
        Cell::new_vertex(id, parent, Rect::default(), style, "")
    };
    let e = open([
        cell("a", "1", ""),
        cell("b", "1", "locked=1;"),
        cell("g", "1", "group;locked=1;"),
        cell("c", "g", ""),
        cell("d", "1", "editable=0;"),
        cell("m", "1", "movable=0;"),
    ]);
    let ids = list(&["a", "b", "c", "d", "m"]);
    assert_eq!(editable(e.page(0).unwrap(), &ids), ["a", "m"]);
}

#[test]
fn reorder_moves_among_siblings() {
    let tree = [("a", "1"), ("g", "1"), ("g1", "g"), ("g2", "g"), ("b", "1")];
    let mut e =
        open(tree.map(|(id, parent)| Cell::new_vertex(id, parent, Rect::default(), "", "")));
    e.reorder(0, &list(&["a"]), ZOrder::ToFront).unwrap();
    assert_eq!(order(&e), ["0", "1", "g", "g1", "g2", "b", "a"]);
    e.reorder(0, &list(&["a"]), ZOrder::Backward).unwrap();
    assert_eq!(order(&e), ["0", "1", "g", "g1", "g2", "a", "b"]);
    e.reorder(0, &list(&["g"]), ZOrder::Forward).unwrap();
    assert_eq!(order(&e), ["0", "1", "a", "g", "g1", "g2", "b"]);
    e.reorder(0, &list(&["b"]), ZOrder::ToBack).unwrap();
    assert_eq!(order(&e), ["0", "1", "b", "a", "g", "g1", "g2"]);
    e.reorder(0, &list(&["g2"]), ZOrder::ToBack).unwrap();
    assert_eq!(order(&e), ["0", "1", "b", "a", "g", "g2", "g1"]);
    e.reorder(0, &list(&["a", "b"]), ZOrder::ToFront).unwrap();
    assert_eq!(order(&e), ["0", "1", "g", "g2", "g1", "b", "a"]);
}

#[test]
fn the_last_page_cannot_be_deleted() {
    let mut e = editor();
    assert!(matches!(e.delete_page(0), Err(Error::Refused(_))));
    assert!(matches!(e.delete_page(3), Err(Error::NoPage(3))));
    assert_eq!(e.file().pages.len(), 1);
}

/// Three pages in draw.io's own layout, one holding attributes accent does not read.
const THREE: &str = r#"<mxfile host="Electron" version="24.7.17" pages="3">
  <diagram name="A" id="a">
    <mxGraphModel grid="1" gridSize="10" custom="kept">
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
      </root>
    </mxGraphModel>
  </diagram>
  <diagram name="B" id="b" foo="bar">
    <mxGraphModel>
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
        <mxCell id="x" value="X" style="rounded=1;mystery=7;" parent="1" vertex="1" tags="t">
          <mxGeometry x="10" y="20" width="120" height="60" as="geometry" />
        </mxCell>
      </root>
    </mxGraphModel>
  </diagram>
  <diagram name="C" id="c">
    <mxGraphModel>
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
      </root>
    </mxGraphModel>
  </diagram>
</mxfile>
"#;

/// Each `<diagram>` of `xml` as written, in order.
fn diagrams(xml: &str) -> Vec<&str> {
    xml.split("  <diagram ").skip(1).collect()
}

#[test]
fn a_moved_page_is_written_as_it_was_and_undo_puts_it_back() {
    let mut e = Editor::new(File::from_bytes(THREE.as_bytes()).unwrap());
    assert_eq!(e.file().to_xml(), THREE, "the fixture round-trips");
    e.move_page(2, 0).unwrap();
    let names: Vec<_> = e.file().pages.iter().map(Page::name).collect();
    assert_eq!(names, ["C", "A", "B"]);
    let (before, after) = (diagrams(THREE), e.file().to_xml());
    let mut moved = diagrams(&after);
    // The last page's text ends with `</mxfile>`; compare the pages alone.
    let page = |s: &str| s.trim_end_matches("</mxfile>\n").to_string();
    moved.rotate_left(1);
    assert_eq!(
        moved.iter().map(|s| page(s)).collect::<Vec<_>>(),
        before.iter().map(|s| page(s)).collect::<Vec<_>>()
    );
    e.move_page(0, 2).unwrap();
    assert_eq!(e.file().pages[2].name(), "C");
    assert!(e.undo() && e.undo());
    assert_eq!(e.file().to_xml(), THREE);
    assert!(matches!(e.move_page(3, 0), Err(Error::NoPage(3))));
    assert!(matches!(e.move_page(0, 3), Err(Error::NoPage(3))));
    e.move_page(1, 1).unwrap();
    assert!(
        e.can_redo() && !e.can_undo(),
        "no step for a page left where it is"
    );
}

#[test]
fn an_inserted_page_is_blank_and_named_as_draw_io_names_one() {
    let mut e = Editor::new(File::from_bytes(THREE.as_bytes()).unwrap());
    assert_eq!(e.insert_page(1).unwrap(), 1);
    let names: Vec<_> = e.file().pages.iter().map(Page::name).collect();
    assert_eq!(names, ["A", "Page-4", "B", "C"]);
    assert_eq!(e.page(1).unwrap().cells.len(), 2, "the root and a layer");
    // A name a page already has is passed over.
    e.rename_page(0, "Page-5").unwrap();
    assert!(matches!(e.insert_page(5), Err(Error::NoPage(5))));
    assert_eq!(e.insert_page(4).unwrap(), 4);
    assert_eq!(e.page(4).unwrap().name(), "Page-6");
}

#[test]
fn page_edits_made_at_once_are_one_step() {
    let mut e = Editor::new(File::from_bytes(THREE.as_bytes()).unwrap());
    let names = |e: &Editor| -> Vec<String> {
        e.file()
            .pages
            .iter()
            .map(|p| p.name().to_string())
            .collect()
    };
    e.at_once(|e| {
        e.delete_page(2)?;
        e.delete_page(0)
    })
    .unwrap();
    assert_eq!(names(&e), ["B"]);
    assert!(e.undo() && !e.can_undo(), "one step");
    assert_eq!(e.file().to_xml(), THREE);
    // A refusal takes back what came before it, and leaves no step.
    let refused = e.at_once(|e| (0..3).try_for_each(|_| e.delete_page(0)));
    assert!(matches!(refused, Err(Error::Refused(_))));
    assert_eq!(names(&e), ["A", "B", "C"]);
    assert!(!e.can_undo() && e.can_redo());
}

#[test]
fn page_ops_undo() {
    let mut e = editor();
    let before = e.file().pages.clone();
    assert_eq!(e.insert_page(1).unwrap(), 1);
    assert_eq!(e.page(1).unwrap().name(), "Page-2");
    e.rename_page(1, "Second").unwrap();
    e.set_page_attr(0, "background", Some("#ff0000")).unwrap();
    assert_eq!(e.page(1).unwrap().name(), "Second");
    assert_eq!(e.page(0).unwrap().model_attr("background"), Some("#ff0000"));
    e.delete_page(1).unwrap();
    assert_eq!(e.file().pages.len(), 1);
    while e.undo() {}
    assert_eq!(e.file().pages, before);
}

#[test]
fn failed_edits_leave_no_undo_step() {
    let mut e = editor();
    let r = e.move_cells(0, &list(&["a", "nope"]), 1.0, 1.0, &Scene::default());
    assert!(matches!(r, Err(Error::NoCell(_))));
    assert_eq!(geometry(&e, "a").x, 0.0);
    let r = e.set_style(2, &list(&["a"]), "rounded", None);
    assert!(matches!(r, Err(Error::NoPage(2))));
    let r = e.resize(0, "e", Rect::default(), false);
    assert!(matches!(r, Err(Error::Refused(_))));
    let r = e.add_vertex(0, Some("nope"), Rect::default(), "", "");
    assert!(matches!(r, Err(Error::NoCell(_))));
    e.file.pages[0].cells.truncate(1);
    let r = e.add_vertex(0, None, Rect::default(), "", "");
    assert!(matches!(r, Err(Error::Refused(_))), "no layer to go in");
    assert!(!e.can_undo() && !e.dirty());
}

#[test]
fn a_flip_mirrors_what_a_shape_holds_and_turns_its_flip_on_and_off() {
    let group = Cell::new_vertex("g", "1", Rect::new(0.0, 0.0, 100.0, 50.0), "", "");
    let inner = Cell::new_vertex("c", "g", Rect::new(10.0, 5.0, 20.0, 10.0), "", "");
    let mut port = Cell::new_vertex("p", "g", Rect::new(1.0, 0.5, 20.0, 20.0), "", "");
    let g = port.geometry.as_mut().unwrap();
    (g.relative, g.offset) = (true, Some(Point::new(-10.0, -10.0)));
    let mut e = open([group, inner, port]);
    let style = |e: &Editor, id| e.file.pages[0].cell(id).unwrap().style.to_string();
    let drawn = Scene::default();
    e.flip(0, &list(&["g", "c"]), true, &drawn).unwrap();
    assert_eq!(geometry(&e, "c").x, 70.0, "mirrored within g");
    let p = geometry(&e, "p");
    assert_eq!(
        (p.x, p.offset),
        (0.0, Some(Point::new(-10.0, -10.0))),
        "a port on the right edge goes to the left one, still placed by fractions"
    );
    assert_eq!(style(&e, "g"), "flipH=1;legacyAnchorPoints=0;");
    assert_eq!(
        style(&e, "c"),
        "",
        "inside the shape flipped, not flipped itself"
    );
    e.flip(0, &list(&["g"]), true, &drawn).unwrap();
    assert_eq!(geometry(&e, "c").x, 10.0);
    assert_eq!(geometry(&e, "p").x, 1.0);
    assert_eq!(style(&e, "g"), "legacyAnchorPoints=0;");
    e.flip(0, &list(&["g"]), false, &drawn).unwrap();
    let p = geometry(&e, "p");
    assert_eq!((p.y, p.offset), (0.5, Some(Point::new(-10.0, -10.0))));
    assert_eq!(geometry(&e, "c").y, 35.0);
}

#[test]
fn a_flipped_arrow_is_mirrored_across_the_middle_of_its_route() {
    let mut e = Cell::new_edge(
        "e",
        "1",
        (None, Point::new(10.0, 0.0)),
        (None, Point::new(50.0, 20.0)),
        "",
    );
    e.geometry.as_mut().unwrap().points = Some(vec![Point::new(20.0, 40.0)]);
    let shape = Cell::new_vertex("s", "1", Rect::new(200.0, 0.0, 40.0, 40.0), "", "");
    let mut e = open([e, shape]);
    let ends = |e: &Editor| {
        let g = geometry(e, "e");
        [
            g.source_point,
            g.points.as_ref().unwrap().first().copied(),
            g.target_point,
        ]
        .map(|p| p.map(|p| (p.x, p.y)).unwrap())
    };
    let drawn = scene(e.page(0).unwrap());
    e.flip(0, &list(&["e"]), true, &drawn).unwrap();
    assert_eq!(ends(&e), [(50.0, 0.0), (40.0, 40.0), (10.0, 20.0)]);
    assert_eq!(e.file.pages[0].cell("e").unwrap().style.to_string(), "");
    // With a shape: each mirrored across its own middle.
    let drawn = scene(e.page(0).unwrap());
    e.flip(0, &list(&["s", "e"]), false, &drawn).unwrap();
    assert_eq!(ends(&e), [(50.0, 40.0), (40.0, 0.0), (10.0, 20.0)]);
    assert_eq!(geometry(&e, "s").rect(), Rect::new(200.0, 0.0, 40.0, 40.0));
    let style = e.file.pages[0].cell("s").unwrap().style.to_string();
    assert_eq!(style, "flipV=1;legacyAnchorPoints=0;");
}

/// Reversed, an arrow keeps its route and is drawn from its other end, so its head points the
/// other way: its shapes swap with where it meets them and its waypoints run back, a loose end's
/// point goes with its end, and the shape and the locked arrow selected with it stay, in one step.
#[test]
fn a_reversed_arrow_keeps_its_route_and_points_the_other_way() {
    let mut e = editor();
    let page = &mut e.file.pages[0];
    let arrow = page.cell_mut("e").unwrap();
    arrow.style = Style::parse("exitX=1;exitY=0.25;entryX=0;entryY=0.75;sourcePerimeterSpacing=4;");
    arrow.geometry.as_mut().unwrap().points =
        Some(vec![Point::new(70.0, 60.0), Point::new(80.0, 70.0)]);
    let free = (None, Point::new(0.0, 100.0));
    page.cells.push(Cell::new_edge(
        "f",
        "1",
        free,
        (Some("b"), Point::default()),
        "",
    ));
    let pinned = (None, Point::new(0.0, 200.0));
    page.cells.push(Cell::new_edge(
        "l",
        "1",
        pinned,
        (None, Point::default()),
        "locked=1;",
    ));
    let drawn = scene(e.page(0).unwrap());
    let before = drawn.route("e").unwrap().to_vec();
    let steps = e.undo.len();
    e.reverse(0, &list(&["e", "f", "l", "a"]), &drawn).unwrap();
    assert_eq!(e.undo.len(), steps + 1);
    let page = e.page(0).unwrap();
    let ends = |id: &str| {
        let cell = page.cell(id).unwrap();
        (cell.source.as_deref(), cell.target.as_deref())
    };
    assert_eq!(
        (ends("e"), ends("f"), ends("l")),
        ((Some("b"), Some("a")), (Some("b"), None), (None, None))
    );
    let style = &page.cell("e").unwrap().style;
    let keys = [
        "exitX",
        "exitY",
        "entryX",
        "entryY",
        "sourcePerimeterSpacing",
        "targetPerimeterSpacing",
    ];
    assert_eq!(
        keys.map(|k| style.get(k)),
        [
            Some("0"),
            Some("0.75"),
            Some("1"),
            Some("0.25"),
            None,
            Some("4")
        ]
    );
    let points = geometry(&e, "e").points.clone();
    assert_eq!(
        points,
        Some(vec![Point::new(80.0, 70.0), Point::new(70.0, 60.0)])
    );
    let f = geometry(&e, "f");
    assert_eq!(
        (f.source_point, f.target_point),
        (Some(Point::default()), Some(Point::new(0.0, 100.0)))
    );
    assert_eq!(geometry(&e, "l").source_point, Some(Point::new(0.0, 200.0)));
    // The same route, from the other end: the head now sits on `a`.
    let mut after = scene(e.page(0).unwrap()).route("e").unwrap().to_vec();
    after.reverse();
    assert!(
        before
            .iter()
            .zip(&after)
            .all(|(p, q)| p.distance(*q) < 1e-9),
        "{before:?} {after:?}"
    );
    assert_eq!(before.len(), after.len());
    assert!(e.undo() && e.page(0).unwrap().cell("e").unwrap().source.as_deref() == Some("a"));
}

/// A loop routed round its shape takes that route's bends as waypoints kept inside it, which
/// reversed run the other way round it, its ends now met square as an orthogonal arrow's are, as
/// draw.io's Turn does.
#[test]
fn a_reversed_loop_runs_the_other_way_round_its_shape() {
    let shape = Cell::new_vertex("a", "1", Rect::new(100.0, 100.0, 80.0, 40.0), "", "");
    let on_a = (Some("a"), Point::default());
    let mut e = open([shape, Cell::new_edge("o", "1", on_a, on_a, "")]);
    let drawn = scene(e.page(0).unwrap());
    let p = Point::new;
    let bends = [p(200.0, 110.0), p(200.0, 130.0)];
    assert_eq!(drawn.route("o").unwrap()[1..3], bends);
    e.reverse(0, &list(&["o"]), &drawn).unwrap();
    let style = &e.page(0).unwrap().cell("o").unwrap().style;
    assert_eq!(style.get("edgeStyle"), Some("orthogonalEdgeStyle"));
    assert_eq!(style.get("innerLoopWaypoints"), Some("1"));
    assert_eq!(geometry(&e, "o").points, Some(vec![bends[1], bends[0]]));
    let after = scene(e.page(0).unwrap()).route("o").unwrap().to_vec();
    let around = [p(180.0, 130.0), bends[1], bends[0], p(180.0, 110.0)];
    assert_eq!(after, around);
}

#[test]
fn a_pictures_fill_and_line_are_its_background_and_border() {
    let picture = "shape=image;image=x.png;";
    let p = Cell::new_vertex("p", "1", Rect::new(0.0, 0.0, 10.0, 10.0), picture, "");
    let r = Cell::new_vertex("r", "1", Rect::new(20.0, 0.0, 10.0, 10.0), "", "");
    let mut e = open([p, r]);
    let look = [
        ("fillColor", Some("#ff0000")),
        ("strokeColor", Some("#00ff00")),
    ];
    e.set_styles(0, &list(&["p", "r"]), &look).unwrap();
    let style = |id| e.file.pages[0].cell(id).unwrap().style.to_string();
    assert_eq!(
        style("p"),
        format!("{picture}imageBackground=#ff0000;imageBorder=#00ff00;")
    );
    assert_eq!(style("r"), "fillColor=#ff0000;strokeColor=#00ff00;");
}

#[test]
fn a_pasted_page_is_a_copy_with_ids_of_its_own() {
    let mut e = editor();
    e.set_page_attr(0, "background", Some("#ff0000")).unwrap();
    let copied = e.page(0).unwrap().clone();
    assert_eq!(e.paste_page(1, &copied).unwrap(), 1);
    assert_eq!(e.paste_page(2, &copied).unwrap(), 2);
    let pages = &e.file().pages;
    let names: Vec<_> = pages.iter().map(Page::name).collect();
    assert_eq!(names, ["P", "P", "P"], "draw.io allows a name twice");
    let page_ids: HashSet<_> = pages
        .iter()
        .map(|p| crate::model::attr(&p.attrs, "id"))
        .collect();
    assert_eq!(page_ids.len(), 3);
    let cell_ids: HashSet<_> = pages.iter().flat_map(|p| &p.cells).map(|c| &c.id).collect();
    assert_eq!(
        cell_ids.len(),
        3 * copied.cells.len(),
        "no id twice in the file"
    );
    // Renumbered from the root as draw.io's Duplicate Page does, the edge on the copies of its
    // boxes, and the page's attributes, styles and geometry kept.
    let paste = &pages[1];
    let prefix = paste.cells[0].id.strip_suffix("-0").unwrap();
    assert_eq!(prefix.len(), 20);
    let edge = paste.cells.iter().find(|c| c.edge).unwrap();
    let id = |n: usize| Some(format!("{prefix}-{n}"));
    assert_eq!(
        (&edge.parent, &edge.source, &edge.target),
        (&id(1), &id(2), &id(3))
    );
    assert_eq!(paste.model_attrs, copied.model_attrs);
    for (copy, cell) in paste.cells.iter().zip(&copied.cells) {
        assert_eq!((&copy.style, &copy.geometry), (&cell.style, &cell.geometry));
    }
    assert!(e.undo());
    assert_eq!(e.file().pages.len(), 2, "one paste, one step");
    assert!(matches!(e.paste_page(3, &copied), Err(Error::NoPage(3))));
}

/// The rectangle of cell `id` on the page.
fn at(e: &Editor, id: &str) -> Rect {
    e.page(0).unwrap().absolute_rect(id).unwrap()
}

#[test]
fn a_group_fits_what_it_holds_as_it_moves_grows_and_shrinks() {
    // Left loose by the file, wider than the 40-unit squares it holds 60 apart.
    let mut e = open([
        Cell::new_vertex("g", "1", Rect::new(100.0, 50.0, 300.0, 100.0), "group", ""),
        Cell::new_vertex("a", "g", Rect::new(0.0, 0.0, 40.0, 40.0), "", "a"),
        Cell::new_vertex("b", "g", Rect::new(60.0, 0.0, 40.0, 40.0), "", "b"),
    ]);
    e.set_style(0, &list(&["a"]), "fillColor", Some("#ff0000"))
        .unwrap();
    let loose = Rect::new(100.0, 50.0, 300.0, 100.0);
    assert_eq!(
        geometry(&e, "g").rect(),
        loose,
        "fitted only once a member moves"
    );
    e.move_cells(0, &list(&["a"]), -30.0, 20.0, &Scene::default())
        .unwrap();
    // Out to the left and down: the corner moves and b's offset with it, so b stays put.
    assert_eq!(geometry(&e, "g").rect(), Rect::new(70.0, 50.0, 130.0, 60.0));
    assert_eq!(at(&e, "a"), Rect::new(70.0, 70.0, 40.0, 40.0));
    assert_eq!(at(&e, "b"), Rect::new(160.0, 50.0, 40.0, 40.0));
    assert_eq!(geometry(&e, "b").rect(), Rect::new(90.0, 0.0, 40.0, 40.0));
    // The fit is part of the move's step.
    assert!(e.undo());
    assert_eq!(geometry(&e, "g").rect(), loose);
    assert_eq!(geometry(&e, "a").rect(), Rect::new(0.0, 0.0, 40.0, 40.0));
    // A member resized and one deleted take it in, and the last one deleted takes it away.
    e.resize(0, "b", Rect::new(160.0, 50.0, 20.0, 20.0), false)
        .unwrap();
    assert_eq!(geometry(&e, "g").rect(), Rect::new(100.0, 50.0, 80.0, 40.0));
    e.delete(0, &list(&["a"])).unwrap();
    assert_eq!(geometry(&e, "g").rect(), Rect::new(160.0, 50.0, 20.0, 20.0));
    assert_eq!(geometry(&e, "b").rect(), Rect::new(0.0, 0.0, 20.0, 20.0));
    e.delete(0, &list(&["b"])).unwrap();
    assert_eq!(order(&e), ["0", "1"]);
}

#[test]
fn nested_groups_fit_outward_and_a_container_only_grows() {
    let mut e = open([
        Cell::new_vertex("G", "1", Rect::new(0.0, 0.0, 100.0, 40.0), "group", ""),
        Cell::new_vertex("g", "G", Rect::new(60.0, 0.0, 40.0, 40.0), "group", ""),
        Cell::new_vertex("a", "G", Rect::new(0.0, 0.0, 40.0, 40.0), "", ""),
        Cell::new_vertex("b", "g", Rect::new(0.0, 0.0, 40.0, 40.0), "", ""),
        Cell::new_vertex(
            "s",
            "1",
            Rect::new(200.0, 0.0, 100.0, 100.0),
            "swimlane",
            "",
        ),
        Cell::new_vertex("c", "s", Rect::new(10.0, 30.0, 20.0, 20.0), "", ""),
    ]);
    e.resize(0, "b", Rect::new(60.0, 0.0, 40.0, 80.0), false)
        .unwrap();
    assert_eq!(geometry(&e, "g").rect(), Rect::new(60.0, 0.0, 40.0, 80.0));
    assert_eq!(geometry(&e, "G").rect(), Rect::new(0.0, 0.0, 100.0, 80.0));
    let drawn = Scene::default();
    e.move_cells(0, &list(&["c"]), 100.0, 0.0, &drawn).unwrap();
    let grown = Rect::new(200.0, 0.0, 130.0, 100.0);
    assert_eq!(geometry(&e, "s").rect(), grown, "grown right to hold c");
    e.move_cells(0, &list(&["c"]), -150.0, 0.0, &drawn).unwrap();
    assert_eq!(
        geometry(&e, "s").rect(),
        grown,
        "neither shrunk nor grown left"
    );
    // A lane is left to the pool that stacks it.
    let pool = "swimlane;childLayout=stackLayout;";
    let mut e = open([
        Cell::new_vertex("P", "1", Rect::new(0.0, 0.0, 100.0, 100.0), pool, ""),
        Cell::new_vertex("L", "P", Rect::new(0.0, 20.0, 100.0, 80.0), "swimlane", ""),
        Cell::new_vertex("c", "L", Rect::new(10.0, 30.0, 20.0, 20.0), "", ""),
    ]);
    e.move_cells(0, &list(&["c"]), 100.0, 0.0, &drawn).unwrap();
    let lane = Rect::new(0.0, 20.0, 100.0, 80.0);
    assert_eq!(geometry(&e, "L").rect(), lane);
}

/// A swimlane with `transparentBounds=1`, as draw.io's layout containers are, is measured, drawn
/// and met by an arrow round what it holds, its title bar above and its footer below, while what
/// it holds is placed from its stored corner (`Graph.getTransparentBounds`).
#[test]
fn a_swimlane_sized_by_what_it_holds_is_drawn_round_it_title_and_all() {
    let lane = "swimlane;transparentBounds=1;startSize=20.7;footerSize=5;";
    let e = open([
        Cell::new_vertex("s", "1", Rect::new(10.0, 0.0, 0.0, 0.0), lane, ""),
        Cell::new_vertex("a", "s", Rect::new(100.0, 50.0, 40.0, 40.0), "", ""),
        Cell::new_vertex("b", "1", Rect::new(400.0, 50.0, 40.0, 40.0), "", ""),
        Cell::new_edge(
            "e",
            "1",
            (Some("b"), Point::default()),
            (Some("s"), Point::default()),
            "",
        ),
    ]);
    let page = e.page(0).unwrap();
    let boxed = Rect::new(110.0, 30.0, 40.0, 65.0);
    assert_eq!(bounds(page, page.cell("s").unwrap()), Some(boxed));
    let drawn = scene(page);
    assert_eq!(drawn.bounds_of("s"), Some(boxed.grow(0.5)));
    assert_eq!(
        drawn.bounds_of("a"),
        Some(Rect::new(110.0, 50.0, 40.0, 40.0).grow(0.5))
    );
    let end = drawn.route("e").and_then(|r| r.last().copied());
    assert!(
        end.is_some_and(|p| (p.x - 150.0).abs() < 1e-6),
        "on its right side: {end:?}"
    );
    // Turned to the north, its title is on its left, as draw.io's direction puts it.
    let turned = Style::parse("swimlane;transparentBounds=1;startSize=20;direction=north;");
    let style = turned.resolve(false);
    assert_eq!(fit::room(&style), [0.0, 0.0, 0.0, 20.0]);
}

#[test]
fn a_group_sized_by_what_it_holds_keeps_its_geometry_at_nothing() {
    let tb = "group;transparentBounds=1;groupPadding=10;";
    let mut e = open([
        Cell::new_vertex("G", "1", Rect::new(0.0, 0.0, 10.0, 10.0), "group", ""),
        Cell::new_vertex("t", "G", Rect::default(), tb, ""),
        Cell::new_vertex("a", "t", Rect::new(100.0, 50.0, 40.0, 40.0), "", ""),
        Cell::new_vertex("b", "t", Rect::new(160.0, 50.0, 40.0, 40.0), "", ""),
    ]);
    let boxed = |e: &Editor| {
        let page = e.page(0).unwrap();
        bounds(page, page.cell("t").unwrap())
    };
    let padded = Rect::new(90.0, 40.0, 120.0, 60.0);
    assert_eq!(boxed(&e), Some(padded), "what it holds and its padding");
    // Moved by what it holds, the group round it fitting that.
    e.move_cells(0, &list(&["t"]), 10.0, 0.0, &Scene::default())
        .unwrap();
    assert_eq!(geometry(&e, "t").rect(), Rect::default());
    assert_eq!(at(&e, "a"), Rect::new(110.0, 50.0, 40.0, 40.0));
    assert_eq!(
        geometry(&e, "G").rect(),
        Rect::new(100.0, 40.0, 120.0, 60.0)
    );
    assert_eq!(geometry(&e, "a").rect(), Rect::new(10.0, 10.0, 40.0, 40.0));
    assert_eq!(boxed(&e), Some(padded.translate(10.0, 0.0)));
    let resized = e.resize(0, "t", Rect::new(0.0, 0.0, 50.0, 50.0), false);
    assert!(resized.is_err(), "its size is what it holds");
    let copy = e.duplicate(0, &list(&["t"]), true).unwrap();
    assert_eq!(geometry(&e, &copy[0]).rect(), Rect::default());
    e.delete(0, &copy).unwrap();
    // Copied out of G, pasted onto the layer and flipped, it keeps it too.
    let page = e.page(0).unwrap();
    let xml = crate::clipboard::copy(page, &list(&["t"]), &scene(page));
    let from = crate::clipboard::pages_in(&xml);
    let pasted = e.paste(0, None, &from, 0.0, 0.0).unwrap();
    assert_eq!(geometry(&e, &pasted[0]).rect(), Rect::default());
    let page = e.page(0).unwrap();
    let held: Vec<CellId> = page.children(&pasted[0]).map(|c| c.id.clone()).collect();
    assert_eq!(at(&e, &held[0]), Rect::new(110.0, 50.0, 40.0, 40.0));
    e.flip(0, &pasted, true, &Scene::default()).unwrap();
    assert_eq!(geometry(&e, &pasted[0]).rect(), Rect::default());
    let flipped = [at(&e, &held[0]), at(&e, &held[1])];
    assert_eq!((flipped[0].x, flipped[1].x), (170.0, 110.0), "mirrored");
    e.delete(0, &pasted).unwrap();
    // With the last of what it holds the group goes, and the group it was the last of after it.
    e.delete(0, &list(&["a", "b"])).unwrap();
    assert_eq!(order(&e), ["0", "1"]);
}

#[test]
fn a_shape_resized_scales_what_it_holds_as_draw_io_s_handles_do() {
    let shape = |id, parent, r, style| Cell::new_vertex(id, parent, r, style, "");
    let (from, to) = (Point::new(0.0, 40.0), Point::new(100.0, 40.0));
    let mut line = Cell::new_edge("e", "g", (None, from), (None, to), "");
    line.geometry.as_mut().unwrap().points = Some(vec![Point::new(50.0, 20.0)]);
    let mut e = open([
        shape("g", "1", Rect::new(100.0, 50.0, 100.0, 40.0), "group"),
        shape("a", "g", Rect::new(0.0, 0.0, 40.0, 40.0), ""),
        shape("b", "g", Rect::new(60.0, 0.0, 40.0, 40.0), "aspect=fixed;"),
        line,
        shape("s", "1", Rect::new(300.0, 0.0, 100.0, 100.0), "swimlane"),
        shape("c", "s", Rect::new(10.0, 30.0, 20.0, 20.0), ""),
    ]);
    // Twice as wide: a shape and the line's points with it, one of fixed proportions by the
    // smaller factor, which is 1.
    let wide = Rect::new(100.0, 50.0, 200.0, 40.0);
    e.resize(0, "g", wide, false).unwrap();
    assert_eq!(geometry(&e, "g").rect(), wide);
    assert_eq!(geometry(&e, "a").rect(), Rect::new(0.0, 0.0, 80.0, 40.0));
    assert_eq!(geometry(&e, "b").rect(), Rect::new(120.0, 0.0, 40.0, 40.0));
    let g = geometry(&e, "e");
    assert_eq!(g.target_point, Some(Point::new(200.0, 40.0)));
    assert_eq!(g.points, Some(vec![Point::new(100.0, 20.0)]));
    assert!(e.undo(), "one step");
    assert_eq!(geometry(&e, "a").rect(), Rect::new(0.0, 0.0, 40.0, 40.0));
    // Alone with Alt, or with `recursiveResize=0`, what it holds stays.
    e.resize(0, "g", wide, true).unwrap();
    assert_eq!(geometry(&e, "a").rect(), Rect::new(0.0, 0.0, 40.0, 40.0));
    e.undo();
    e.set_style(0, &list(&["g"]), "recursiveResize", Some("0"))
        .unwrap();
    e.resize(0, "g", wide, false).unwrap();
    assert_eq!(geometry(&e, "a").rect(), Rect::new(0.0, 0.0, 40.0, 40.0));
    // A swimlane keeps its shapes as they are.
    e.resize(0, "s", Rect::new(300.0, 0.0, 200.0, 200.0), false)
        .unwrap();
    assert_eq!(geometry(&e, "c").rect(), Rect::new(10.0, 30.0, 20.0, 20.0));
}

/// A page measured at once places each vertex as `bounds` and `anchors` measure it alone: in
/// groups, under a chain of groups with `transparentBounds=1`, as a port and on one, hidden, and
/// on an edge. A cell in a `parent` loop or under no root has no place.
#[test]
fn a_page_placed_at_once_is_where_each_cell_is_measured_alone() {
    let xml = r#"<mxfile><diagram name="P" id="p"><mxGraphModel><root>
        <mxCell id="0"/><mxCell id="1" parent="0"/>
        <mxCell id="g" parent="1" vertex="1" style="group"><mxGeometry x="10" y="20" width="200" height="100" as="geometry"/></mxCell>
        <mxCell id="a" parent="g" vertex="1" style="ellipse"><mxGeometry x="5" y="5" width="40" height="30" as="geometry"/></mxCell>
        <mxCell id="p" parent="a" vertex="1" style=""><mxGeometry x="1" y="0.5" width="10" height="10" relative="1" as="geometry"><mxPoint x="-5" y="-5" as="offset"/></mxGeometry></mxCell>
        <mxCell id="q" parent="p" vertex="1" style=""><mxGeometry x="2" y="3" width="4" height="4" as="geometry"/></mxCell>
        <mxCell id="t" parent="1" vertex="1" style="group;transparentBounds=1;groupPadding=4;"><mxGeometry as="geometry"/></mxCell>
        <mxCell id="u" parent="t" vertex="1" style="swimlane;transparentBounds=1;startSize=20;"><mxGeometry as="geometry"/></mxCell>
        <mxCell id="b" parent="u" vertex="1" style=""><mxGeometry x="300" y="40" width="20" height="20" as="geometry"/></mxCell>
        <mxCell id="tp" parent="t" vertex="1" style=""><mxGeometry x="0.5" y="1" width="6" height="6" relative="1" as="geometry"/></mxCell>
        <mxCell id="h" parent="g" vertex="1" visible="0" style=""><mxGeometry x="50" y="50" width="10" height="10" as="geometry"/></mxCell>
        <mxCell id="empty" parent="1" vertex="1" style="group;transparentBounds=1;"><mxGeometry x="7" y="8" as="geometry"/></mxCell>
        <mxCell id="e" parent="1" edge="1" source="a" target="b" style=""><mxGeometry relative="1" as="geometry"/></mxCell>
        <mxCell id="l" parent="e" vertex="1" style="text"><mxGeometry x="-0.5" width="10" height="10" relative="1" as="geometry"/></mxCell>
        <mxCell id="on" parent="e" vertex="1" style=""><mxGeometry x="3" y="4" width="10" height="10" as="geometry"/></mxCell>
        <mxCell id="x" parent="y" vertex="1" style=""><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>
        <mxCell id="y" parent="x" vertex="1" style=""><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>
        <mxCell id="lost" parent="nowhere" vertex="1" style=""><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>
        </root></mxGraphModel></diagram></mxfile>"#;
    let file = File::from_bytes(xml.as_bytes()).unwrap();
    let page = &file.pages[0];
    let placed = Placed::of(page);
    for id in [
        "g", "a", "p", "q", "t", "u", "b", "tp", "h", "empty", "l", "on",
    ] {
        let cell = page.cell(id).unwrap();
        assert_eq!(placed.bounds(id), bounds(page, cell), "{id}");
        let alone = crate::anchors(page, id);
        assert_eq!(crate::anchors_placed(page, cell, &placed), alone, "{id}");
    }
    assert!(!crate::anchors(page, "p").is_empty() && placed.bounds("t").is_some());
    for id in ["x", "y", "lost"] {
        assert_eq!(placed.bounds(id), None, "{id}");
        assert_eq!(placed.end(id), None, "{id}");
    }
}
